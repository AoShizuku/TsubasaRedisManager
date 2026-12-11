use super::context::{require_connection_name, spawn_task, TaskCtx, TaskEventSink};
use crate::error::{AppError, AppResult};
use crate::models::TaskEventItem;
use crate::services::connection;
use crate::state::AppState;
use futures_util::{Stream, StreamExt};

pub async fn start_monitor_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
) -> AppResult<crate::models::TaskStarted> {
    let config = connection::session_config(state, &connection_id).await?;
    let connection_name = require_connection_name(state, &connection_id).await?;
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        "monitor".into(),
        vec![],
        move |ctx| run_monitor_task(ctx, config),
    )
    .await
}

pub async fn start_subscription_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    options: crate::models::SubscriptionTaskOptions,
) -> AppResult<crate::models::TaskStarted> {
    let (kind, values) = normalize_subscription_options(&options)?;
    let config = connection::session_config(state, &connection_id).await?;
    let connection_name = require_connection_name(state, &connection_id).await?;
    let task_type = match kind {
        crate::models::SubscriptionKind::Subscribe => "subscribe",
        crate::models::SubscriptionKind::Psubscribe => "psubscribe",
    };
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        task_type.into(),
        vec![],
        move |ctx| run_subscription_task(ctx, config, kind, values),
    )
    .await
}

/// Monitor / 订阅建连的一步（开专用连接、进 MONITOR、订阅）回来之后的检查点。
///
/// **取消优先于失败**：这一步回来时取消已经到了，就报取消、收手，不管它成没成——
/// 用户已经不要这个任务了。没有取消、这一步失败了，任务判失败。成了才交回结果。
async fn setup_step<T, E>(
    ctx: &TaskCtx,
    result: Result<T, E>,
    into_error: impl FnOnce(E) -> AppError,
) -> Option<T> {
    if ctx.stop_if_cancelled().await {
        return None;
    }
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            ctx.fail(&into_error(error)).await;
            None
        }
    }
}

/// 专用连接已经开好、在它上面进 MONITOR / 订阅失败。
fn connection_failed(error: redis::RedisError) -> AppError {
    AppError::RedisConnectionFailed(error.to_string())
}

/// 把流上的每一条转成事件项发出去，直到取消（收手）或流结束（完成，终态不被覆盖）。
///
/// 每次至多等 100ms 就回到循环顶查一次取消：流上一直没有消息时，取消也要及时落地。
async fn relay_stream<M>(
    ctx: &TaskCtx,
    mut stream: impl Stream<Item = M> + Unpin,
    to_item: impl Fn(M) -> TaskEventItem,
) {
    let mut received = 0_u64;
    loop {
        if ctx.stop_if_cancelled().await {
            return;
        }

        tokio::select! {
            message = stream.next() => {
                match message {
                    Some(message) => {
                        if ctx.stop_if_cancelled().await {
                            return;
                        }
                        received += 1;
                        ctx.report_stream_item(received, to_item(message)).await;
                    }
                    None => {
                        ctx.complete().await;
                        return;
                    }
                }
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
        }
    }
}

async fn run_monitor_task(ctx: TaskCtx, config: crate::models::ConnectionConfig) {
    if ctx.stop_if_cancelled().await {
        return;
    }
    let Some(dedicated) = setup_step(
        &ctx,
        connection::open_dedicated_client(&config).await,
        std::convert::identity,
    )
    .await
    else {
        return;
    };
    let Some(monitor) = setup_step(
        &ctx,
        dedicated.client.get_async_monitor().await,
        connection_failed,
    )
    .await
    else {
        return;
    };
    // 专用连接的资源（隧道等）要活得比流久：流在 `relay_stream` 返回时先 drop，资源后 drop。
    let _resources = dedicated.resources;
    relay_stream(&ctx, monitor.into_on_message::<String>(), |raw| {
        parse_monitor_line(&raw)
    })
    .await;
}

async fn run_subscription_task(
    ctx: TaskCtx,
    config: crate::models::ConnectionConfig,
    kind: crate::models::SubscriptionKind,
    values: Vec<String>,
) {
    if ctx.stop_if_cancelled().await {
        return;
    }
    let Some(dedicated) = setup_step(
        &ctx,
        connection::open_dedicated_client(&config).await,
        std::convert::identity,
    )
    .await
    else {
        return;
    };
    let Some(mut pubsub) = setup_step(
        &ctx,
        dedicated.client.get_async_pubsub().await,
        connection_failed,
    )
    .await
    else {
        return;
    };
    let subscribed = match kind {
        crate::models::SubscriptionKind::Subscribe => pubsub.subscribe(values.as_slice()).await,
        crate::models::SubscriptionKind::Psubscribe => pubsub.psubscribe(values.as_slice()).await,
    };
    if setup_step(&ctx, subscribed, connection_failed)
        .await
        .is_none()
    {
        return;
    }
    // 同 Monitor：流先 drop，资源后 drop。
    let _resources = dedicated.resources;
    relay_stream(&ctx, pubsub.on_message(), |message| {
        let channel = message.get_channel_name().to_string();
        let pattern = message.get_pattern::<Option<String>>().unwrap_or(None);
        let payload = message
            .get_payload::<String>()
            .unwrap_or_else(|_| String::from_utf8_lossy(message.get_payload_bytes()).into_owned());
        pubsub_event_item(&channel, pattern.as_deref(), &payload)
    })
    .await;
}

fn pubsub_event_item(channel: &str, pattern: Option<&str>, message: &str) -> TaskEventItem {
    TaskEventItem::PubSubMessage {
        channel: channel.to_string(),
        pattern: pattern.map(|value| value.to_string()),
        message: message.to_string(),
    }
}

fn normalize_subscription_options(
    options: &crate::models::SubscriptionTaskOptions,
) -> AppResult<(crate::models::SubscriptionKind, Vec<String>)> {
    let values = match options.kind {
        crate::models::SubscriptionKind::Subscribe => &options.channels,
        crate::models::SubscriptionKind::Psubscribe => &options.patterns,
    };
    let values = values
        .iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    if values.is_empty() {
        return Err(AppError::TaskInvalidRequest(
            "Subscription requires at least one channel or pattern".into(),
        ));
    }
    Ok((options.kind.clone(), values))
}

fn parse_monitor_line(raw: &str) -> TaskEventItem {
    fn unknown(raw: &str) -> TaskEventItem {
        TaskEventItem::Monitor {
            timestamp: String::new(),
            database: None,
            source: None,
            args: vec![],
            raw: raw.into(),
        }
    }

    let Some((timestamp, rest)) = raw.split_once(' ') else {
        return unknown(raw);
    };
    let Ok(timestamp_value) = timestamp.parse::<f64>() else {
        return unknown(raw);
    };
    if timestamp.is_empty() || !timestamp_value.is_finite() {
        return unknown(raw);
    }

    let Some(metadata_and_args) = rest.trim_start().strip_prefix('[') else {
        return unknown(raw);
    };
    let Some(metadata_end) = metadata_and_args.find(']') else {
        return unknown(raw);
    };

    let metadata = &metadata_and_args[..metadata_end];
    let args_input = metadata_and_args[metadata_end + 1..].trim_start();
    let mut metadata_parts = metadata.split_whitespace();
    let Some(database) = metadata_parts
        .next()
        .and_then(|database| database.parse::<i64>().ok())
    else {
        return unknown(raw);
    };
    let Some(source) = metadata_parts.next().filter(|source| !source.is_empty()) else {
        return unknown(raw);
    };
    if metadata_parts.next().is_some() {
        return unknown(raw);
    }
    let Some(args) = parse_monitor_quoted_args(args_input) else {
        return unknown(raw);
    };
    if args.is_empty() {
        return unknown(raw);
    }

    TaskEventItem::Monitor {
        timestamp: timestamp.into(),
        database: Some(database),
        source: Some(source.into()),
        args,
        raw: raw.into(),
    }
}

fn parse_monitor_quoted_args(input: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quote = false;
    let mut escaped = false;
    let mut just_closed_quote = false;

    for ch in input.chars() {
        if !in_quote {
            if ch == '"' {
                if just_closed_quote {
                    return None;
                }
                in_quote = true;
                current.clear();
                just_closed_quote = false;
            } else if ch.is_whitespace() {
                just_closed_quote = false;
                continue;
            } else {
                return None;
            }
            continue;
        }

        if escaped {
            let value = match ch {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                other => other,
            };
            current.push(value);
            escaped = false;
            continue;
        }

        match ch {
            '\\' => escaped = true,
            '"' => {
                args.push(current.clone());
                current.clear();
                in_quote = false;
                just_closed_quote = true;
            }
            other => current.push(other),
        }
    }

    if in_quote || escaped {
        return None;
    }

    Some(args)
}

#[cfg(test)]
mod tests {
    use super::{
        connection_failed, normalize_subscription_options, parse_monitor_line, pubsub_event_item,
        relay_stream, setup_step,
    };
    use crate::error::AppError;
    use crate::models::{SubscriptionKind, SubscriptionTaskOptions, TaskEventItem, TaskStatus};
    use crate::services::task::registry::{cancel_task, get_task_status};
    use crate::services::task::test_support::{attached_ctx, failed_code, only_event, take_events};
    use crate::state::AppState;

    #[test]
    fn parses_redis_monitor_line_into_event_item() {
        let raw = r#"1710000000.123456 [2 127.0.0.1:60123] "SET" "user:1" "Ada""#;

        let item = parse_monitor_line(raw);

        assert_eq!(
            item,
            TaskEventItem::Monitor {
                timestamp: "1710000000.123456".into(),
                database: Some(2),
                source: Some("127.0.0.1:60123".into()),
                args: vec!["SET".into(), "user:1".into(), "Ada".into()],
                raw: raw.into(),
            }
        );
    }

    #[test]
    fn monitor_parser_preserves_raw_line_when_shape_is_unknown() {
        let raw = "unexpected monitor payload";

        let item = parse_monitor_line(raw);

        assert_eq!(
            item,
            TaskEventItem::Monitor {
                timestamp: "".into(),
                database: None,
                source: None,
                args: vec![],
                raw: raw.into(),
            }
        );
    }

    #[test]
    fn monitor_parser_treats_malformed_header_as_unknown() {
        let raw = r#"1710000000.123456 [] "SET""#;

        assert_eq!(
            parse_monitor_line(raw),
            TaskEventItem::Monitor {
                timestamp: "".into(),
                database: None,
                source: None,
                args: vec![],
                raw: raw.into(),
            }
        );
    }

    #[test]
    fn monitor_parser_treats_non_finite_timestamp_as_unknown() {
        let raw = r#"NaN [0 127.0.0.1:6379] "PING""#;

        assert_eq!(
            parse_monitor_line(raw),
            TaskEventItem::Monitor {
                timestamp: "".into(),
                database: None,
                source: None,
                args: vec![],
                raw: raw.into(),
            }
        );
    }

    /// 建连一步：取消优先于失败；没取消时失败判任务失败（连接失败），成了交回结果、不发事件。
    #[tokio::test]
    async fn setup_step_reports_cancel_before_failure() {
        let state = AppState::default();
        let refused = || redis::RedisError::from(std::io::Error::other("refused"));

        let (ctx, events) = attached_ctx(&state, "monitor").await;
        assert_eq!(
            setup_step(&ctx, Ok::<_, redis::RedisError>(7), connection_failed).await,
            Some(7)
        );
        assert!(take_events(&events).is_empty());
        assert_eq!(
            setup_step(&ctx, Err::<(), _>(refused()), connection_failed).await,
            None
        );
        let event = only_event(&events);
        assert_eq!(event.status, TaskStatus::Failed);
        assert_eq!(
            failed_code(&get_task_status(&state, &ctx.task_id).await.unwrap()),
            Some("redis.connection_failed")
        );

        for result in [Ok(()), Err(refused())] {
            let (ctx, events) = attached_ctx(&state, "monitor").await;
            cancel_task(&state, &ctx.task_id).await.unwrap();
            assert_eq!(setup_step(&ctx, result, connection_failed).await, None);
            let event = only_event(&events);
            assert_eq!(event.status, TaskStatus::Cancelled);
            assert_eq!(event.notice, None);
        }
    }

    /// 转发流：每条一个进行中事件、计数是收到的条数，流结束即完成；已取消的一条也不转。
    #[tokio::test]
    async fn relay_stream_forwards_each_message_until_the_stream_ends() {
        let state = AppState::default();
        let to_item = |line: &str| parse_monitor_line(line);
        let lines = [
            r#"1710000000.000001 [0 127.0.0.1:6379] "PING""#,
            r#"1710000000.000002 [0 127.0.0.1:6379] "GET" "k""#,
        ];

        let (ctx, events) = attached_ctx(&state, "monitor").await;
        relay_stream(&ctx, futures_util::stream::iter(lines), to_item).await;
        let events = take_events(&events);
        let summary: Vec<_> = events
            .iter()
            .map(|event| (event.status.clone(), event.processed, event.succeeded))
            .collect();
        assert_eq!(
            summary,
            vec![
                (TaskStatus::Progress, 1, 1),
                (TaskStatus::Progress, 2, 2),
                (TaskStatus::Completed, 2, 2),
            ]
        );
        assert_eq!(events[0].items, vec![parse_monitor_line(lines[0])]);
        assert_eq!(events[1].items, vec![parse_monitor_line(lines[1])]);
        assert!(events[2].items.is_empty());

        let (ctx, events) = attached_ctx(&state, "monitor").await;
        cancel_task(&state, &ctx.task_id).await.unwrap();
        relay_stream(&ctx, futures_util::stream::iter(lines), to_item).await;
        let event = only_event(&events);
        assert_eq!(event.status, TaskStatus::Cancelled);
        assert_eq!(event.processed, 0);
    }

    /// 进行中才记数、才发；取消之后到的一条既不记数也不发。
    #[tokio::test]
    async fn stream_items_are_reported_only_while_in_progress() {
        let state = AppState::default();
        let (ctx, events) = attached_ctx(&state, "psubscribe").await;
        let item = pubsub_event_item("news:1", Some("news:*"), "hello");

        ctx.report_stream_item(1, item.clone()).await;
        let event = only_event(&events);
        assert_eq!(event.status, TaskStatus::Progress);
        assert_eq!(event.processed, 1);
        assert_eq!(event.items, vec![item.clone()]);

        cancel_task(&state, &ctx.task_id).await.unwrap();
        ctx.report_stream_item(2, item).await;
        assert!(take_events(&events).is_empty());
        let snapshot = get_task_status(&state, &ctx.task_id).await.unwrap();
        assert_eq!(snapshot.status, TaskStatus::Cancelled);
        assert_eq!(snapshot.processed, 1);
    }

    #[test]
    fn builds_pubsub_task_items_for_message_and_pmessage() {
        assert_eq!(
            pubsub_event_item("news", None, "hello"),
            TaskEventItem::PubSubMessage {
                channel: "news".into(),
                pattern: None,
                message: "hello".into(),
            }
        );
        assert_eq!(
            pubsub_event_item("news:1", Some("news:*"), "hello"),
            TaskEventItem::PubSubMessage {
                channel: "news:1".into(),
                pattern: Some("news:*".into()),
                message: "hello".into(),
            }
        );
    }

    #[test]
    fn normalizes_subscription_options_for_channels_and_patterns() {
        let options = SubscriptionTaskOptions {
            kind: SubscriptionKind::Subscribe,
            channels: vec![" news ".into(), "".into(), "  ".into(), "alerts".into()],
            patterns: vec!["ignored:*".into()],
        };

        let (kind, values) = normalize_subscription_options(&options).unwrap();

        assert_eq!(kind, SubscriptionKind::Subscribe);
        assert_eq!(values, vec!["news", "alerts"]);

        let options = SubscriptionTaskOptions {
            kind: SubscriptionKind::Psubscribe,
            channels: vec!["ignored".into()],
            patterns: vec![" news:* ".into(), "".into()],
        };

        let (kind, values) = normalize_subscription_options(&options).unwrap();

        assert_eq!(kind, SubscriptionKind::Psubscribe);
        assert_eq!(values, vec!["news:*"]);
    }

    #[test]
    fn normalize_subscription_options_rejects_empty_selected_values() {
        let options = SubscriptionTaskOptions {
            kind: SubscriptionKind::Subscribe,
            channels: vec![" ".into()],
            patterns: vec!["news:*".into()],
        };

        let error = normalize_subscription_options(&options).unwrap_err();

        assert!(matches!(error, AppError::TaskInvalidRequest(_)));
        assert_eq!(
            error.payload().detail.as_deref(),
            Some("Subscription requires at least one channel or pattern")
        );
    }

    #[test]
    fn serializes_phase3b_task_items_with_camel_case_payloads() {
        let monitor = TaskEventItem::Monitor {
            timestamp: "1710000000.123456".into(),
            database: Some(0),
            source: Some("127.0.0.1:6379".into()),
            args: vec!["SET".into(), "a".into(), "1".into()],
            raw: r#"1710000000.123456 [0 127.0.0.1:6379] "SET" "a" "1""#.into(),
        };
        let message = TaskEventItem::PubSubMessage {
            channel: "news".into(),
            pattern: None,
            message: "hello".into(),
        };
        let file = TaskEventItem::File {
            path: "D:\\dump.csv".into(),
        };

        assert_eq!(
            serde_json::to_value(monitor).unwrap(),
            serde_json::json!({
                "type": "monitor",
                "timestamp": "1710000000.123456",
                "database": 0,
                "source": "127.0.0.1:6379",
                "args": ["SET", "a", "1"],
                "raw": "1710000000.123456 [0 127.0.0.1:6379] \"SET\" \"a\" \"1\""
            })
        );
        assert_eq!(
            serde_json::to_value(message).unwrap(),
            serde_json::json!({
                "type": "pubSubMessage",
                "channel": "news",
                "pattern": null,
                "message": "hello"
            })
        );
        assert_eq!(
            serde_json::to_value(file).unwrap(),
            serde_json::json!({
                "type": "file",
                "path": "D:\\dump.csv"
            })
        );
    }

    #[test]
    fn deserializes_subscription_task_options_with_camel_case_payloads() {
        let options: SubscriptionTaskOptions = serde_json::from_value(serde_json::json!({
            "kind": "psubscribe",
            "channels": [],
            "patterns": ["news:*"]
        }))
        .unwrap();

        assert_eq!(options.kind, SubscriptionKind::Psubscribe);
        assert!(options.channels.is_empty());
        assert_eq!(options.patterns, vec!["news:*"]);
    }

    #[test]
    fn deserializes_subscription_kind_from_frontend_strings() {
        assert_eq!(
            serde_json::from_str::<SubscriptionKind>(r#""subscribe""#).unwrap(),
            SubscriptionKind::Subscribe
        );
        assert_eq!(
            serde_json::from_str::<SubscriptionKind>(r#""psubscribe""#).unwrap(),
            SubscriptionKind::Psubscribe
        );
    }
}

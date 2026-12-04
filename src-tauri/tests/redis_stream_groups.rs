//! Stream 消费组与 PEL 读取（XINFO GROUPS / CONSUMERS、XPENDING 汇总与明细）的端到端测试。
//! 默认忽略，由 scripts/dev/e2e.ps1 运行。
//!
//! 纯函数部分（回复解析、命令拼装、开区间换算）在 `services/values.rs` 有单元测试；
//! 这里验的是只有真实服务端才说得清的事：各版本 XINFO 多出哪些字段、空 PEL 的汇总形状、
//! 续页在不认 `(` 的 Redis 5 上照样走通、非 UTF-8 的组名与消费者名原样往返、Redis 5 不认 `IDLE`。
//! 凡是两个版本都该成立的，Redis 7（`TEST_REDIS_PORT`）与 Redis 5（`TEST_REDIS_5_PORT`）各跑一次。

use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serial_test::serial;
use tsubasa_redis_manager_lib::error::{AppErrorPayload, AppResult};
use tsubasa_redis_manager_lib::models::{
    ConnectionConfig, ConnectionOpened, RedisText, RedisValue,
};
use tsubasa_redis_manager_lib::services::capabilities::{
    Capability, CapabilityId, CapabilityState,
};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::values::{
    get_stream_consumers, get_stream_groups, get_stream_pending, get_stream_pending_summary,
    StreamPendingEntry, StreamPendingQuery,
};
use tsubasa_redis_manager_lib::state::AppState;

const SERVERS: [&str; 2] = ["TEST_REDIS_PORT", "TEST_REDIS_5_PORT"];

fn port(port_var: &str) -> u16 {
    std::env::var(port_var)
        .unwrap_or_else(|_| panic!("{port_var} is required (run scripts/dev/e2e.ps1)"))
        .parse()
        .unwrap()
}

fn host() -> String {
    std::env::var("TEST_REDIS_HOST").expect("TEST_REDIS_HOST is required")
}

fn config(port_var: &str) -> ConnectionConfig {
    ConnectionConfig {
        host: host(),
        port: port(port_var),
        auth: None,
        username: None,
        db: Some(0),
        name: Some(format!("stream groups e2e ({port_var})")),
        separator: Some(":".into()),
        connection_read_only: Some(false),
        cluster: Some(false),
        ssl_options: None,
        ssh_options: None,
        sentinel_options: None,
    }
}

async fn open(state: &AppState, port_var: &str) -> ConnectionOpened {
    open_connection(state, config(port_var))
        .await
        .unwrap_or_else(|err| panic!("{port_var} should open: {err:?}"))
}

async fn cli(state: &AppState, id: &str, line: &str) -> RedisValue {
    execute_cli(state, id, line)
        .await
        .unwrap_or_else(|err| panic!("{line} failed: {err:?}"))
        .value
}

/// 旁路的直连：CLI 一行文本造不出非 UTF-8 的组名与消费者名，只能按字节直接发。
async fn direct(port_var: &str) -> redis::aio::MultiplexedConnection {
    redis::Client::open(format!("redis://{}:{}/0", host(), port(port_var)))
        .expect("direct client")
        .get_multiplexed_async_connection()
        .await
        .expect("direct connection")
}

fn test_key(name: &str) -> String {
    format!("stream-groups:{name}:{}", uuid::Uuid::new_v4())
}

fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

fn text(value: &RedisText) -> &str {
    value.text.as_deref().expect("name should be UTF-8 text")
}

fn fault<T: std::fmt::Debug>(result: AppResult<T>) -> AppErrorPayload {
    result.expect_err("expected an error").payload()
}

fn query(start: &str, count: usize) -> StreamPendingQuery {
    StreamPendingQuery {
        start: start.into(),
        end: "+".into(),
        count,
        consumer_base64: None,
        min_idle_ms: None,
    }
}

fn ids(entries: &[StreamPendingEntry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.id.as_str()).collect()
}

/// 五条消息 1-1 … 5-1；组 `g` 里 alice 读了前三条、bob 读了后两条，都没确认；
/// 组 `idle` 建在末尾，什么都没读。
async fn seed(state: &AppState, conn: &str, key: &str) {
    for ms in 1..=5 {
        cli(state, conn, &format!("XADD {key} {ms}-1 f v{ms}")).await;
    }
    cli(state, conn, &format!("XGROUP CREATE {key} g 0")).await;
    cli(state, conn, &format!("XGROUP CREATE {key} idle $")).await;
    cli(
        state,
        conn,
        &format!("XREADGROUP GROUP g alice COUNT 3 STREAMS {key} >"),
    )
    .await;
    cli(
        state,
        conn,
        &format!("XREADGROUP GROUP g bob COUNT 2 STREAMS {key} >"),
    )
    .await;
}

/* ── 形状 ─────────────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn groups_consumers_and_the_pel_summary_have_the_documented_shapes() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let redis5 = server == "TEST_REDIS_5_PORT";
        let key = test_key("shape");
        seed(&state, conn, &key).await;

        let groups = get_stream_groups(&state, conn, &key)
            .await
            .unwrap_or_else(|err| panic!("{server}: XINFO GROUPS failed: {err:?}"));
        assert_eq!(groups.len(), 2, "{server}");
        let g = groups
            .iter()
            .find(|group| text(&group.name) == "g")
            .unwrap();
        assert_eq!((g.consumers, g.pending), (2, 5), "{server}");
        assert_eq!(g.last_delivered_id, "5-1", "{server}");
        // entries-read / lag 是 7.0 加的：回复里有才填，不按版本号判断
        if redis5 {
            assert_eq!((g.entries_read, g.lag), (None, None), "{server}");
        } else {
            assert_eq!((g.entries_read, g.lag), (Some(5), Some(0)), "{server}");
        }
        let idle = groups
            .iter()
            .find(|group| text(&group.name) == "idle")
            .unwrap();
        assert_eq!((idle.consumers, idle.pending), (0, 0), "{server}");

        let consumers = get_stream_consumers(&state, conn, &key, &b64(b"g"))
            .await
            .unwrap_or_else(|err| panic!("{server}: XINFO CONSUMERS failed: {err:?}"));
        let pending: Vec<(&str, u64)> = consumers
            .iter()
            .map(|consumer| (text(&consumer.name), consumer.pending))
            .collect();
        assert_eq!(pending, [("alice", 3), ("bob", 2)], "{server}");
        for consumer in &consumers {
            assert!(consumer.idle_ms >= 0, "{server}: {consumer:?}");
            // inactive 是 7.2 加的；redis:7-alpine 是 7.4
            assert_eq!(
                consumer.inactive_ms.is_some(),
                !redis5,
                "{server}: {consumer:?}"
            );
        }
        assert!(get_stream_consumers(&state, conn, &key, &b64(b"idle"))
            .await
            .unwrap()
            .is_empty());

        let summary = get_stream_pending_summary(&state, conn, &key, &b64(b"g"))
            .await
            .unwrap_or_else(|err| panic!("{server}: XPENDING summary failed: {err:?}"));
        assert_eq!(summary.count, 5, "{server}");
        assert_eq!(summary.min_id.as_deref(), Some("1-1"), "{server}");
        assert_eq!(summary.max_id.as_deref(), Some("5-1"), "{server}");
        let holders: Vec<(&str, u64)> = summary
            .consumers
            .iter()
            .map(|consumer| (text(&consumer.name), consumer.count))
            .collect();
        assert_eq!(holders, [("alice", 3), ("bob", 2)], "{server}");

        // 空 PEL：后三格是 nil
        let empty = get_stream_pending_summary(&state, conn, &key, &b64(b"idle"))
            .await
            .unwrap();
        assert_eq!(empty.count, 0, "{server}");
        assert_eq!((empty.min_id, empty.max_id), (None, None), "{server}");
        assert!(empty.consumers.is_empty(), "{server}");

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/* ── 明细与续页 ───────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn pel_pages_resume_exclusively_and_filter_by_consumer() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("pages");
        seed(&state, conn, &key).await;
        let group = b64(b"g");

        // 续页从上一批最后一个 ID 开排他：Redis 5 不认 `(`，后端换成相邻 ID
        let mut seen = Vec::new();
        let mut start = "-".to_string();
        loop {
            let page = get_stream_pending(&state, conn, &key, &group, &query(&start, 2))
                .await
                .unwrap_or_else(|err| panic!("{server}: XPENDING from {start} failed: {err:?}"));
            assert!(page.len() <= 2, "{server}");
            let Some(last) = page.last() else { break };
            start = format!("({}", last.id);
            seen.extend(page);
        }
        assert_eq!(ids(&seen), ["1-1", "2-1", "3-1", "4-1", "5-1"], "{server}");
        let holders: Vec<&str> = seen.iter().map(|entry| text(&entry.consumer)).collect();
        assert_eq!(
            holders,
            ["alice", "alice", "alice", "bob", "bob"],
            "{server}"
        );
        for entry in &seen {
            assert_eq!(entry.deliveries, 1, "{server}: {entry:?}");
            assert!(entry.idle_ms >= 0, "{server}: {entry:?}");
        }

        let mut by_bob = query("-", 10);
        by_bob.consumer_base64 = Some(b64(b"bob"));
        let bob = get_stream_pending(&state, conn, &key, &group, &by_bob)
            .await
            .unwrap();
        assert_eq!(ids(&bob), ["4-1", "5-1"], "{server}");
        by_bob.start = "(4-1".into();
        let bob = get_stream_pending(&state, conn, &key, &group, &by_bob)
            .await
            .unwrap();
        assert_eq!(ids(&bob), ["5-1"], "{server}");

        // 再投递一次：投递次数加一
        cli(&state, conn, &format!("XCLAIM {key} g carol 0 1-1")).await;
        let first = get_stream_pending(&state, conn, &key, &group, &query("-", 1))
            .await
            .unwrap();
        assert_eq!(text(&first[0].consumer), "carol", "{server}");
        assert_eq!(first[0].deliveries, 2, "{server}");

        let bad = fault(get_stream_pending(&state, conn, &key, &group, &query("-", 0)).await);
        assert_eq!(bad.code, "redis.stream_invalid_count", "{server}");
        let bad = fault(get_stream_pending(&state, conn, &key, &group, &query("-", 1_001)).await);
        assert_eq!(bad.code, "redis.stream_invalid_count", "{server}");

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/* ── 不在了的组与 key ─────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn a_vanished_group_or_key_is_reported_as_such() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("vanished");
        seed(&state, conn, &key).await;
        let nope = b64(b"nope");

        let consumers = fault(get_stream_consumers(&state, conn, &key, &nope).await);
        assert_eq!(
            consumers.code, "redis.stream_no_group",
            "{server}: {consumers:?}"
        );
        let summary = fault(get_stream_pending_summary(&state, conn, &key, &nope).await);
        assert_eq!(
            summary.code, "redis.stream_no_group",
            "{server}: {summary:?}"
        );
        let pending = fault(get_stream_pending(&state, conn, &key, &nope, &query("-", 10)).await);
        assert_eq!(
            pending.code, "redis.stream_no_group",
            "{server}: {pending:?}"
        );

        cli(&state, conn, &format!("DEL {key}")).await;
        let groups = fault(get_stream_groups(&state, conn, &key).await);
        assert_eq!(
            groups.code, "redis.stream_key_missing",
            "{server}: {groups:?}"
        );
        let consumers = fault(get_stream_consumers(&state, conn, &key, &b64(b"g")).await);
        assert_eq!(
            consumers.code, "redis.stream_key_missing",
            "{server}: {consumers:?}"
        );
        // XPENDING 对不存在的 key 回的也是 NOGROUP
        let summary = fault(get_stream_pending_summary(&state, conn, &key, &b64(b"g")).await);
        assert_eq!(
            summary.code, "redis.stream_no_group",
            "{server}: {summary:?}"
        );
        close_connection(&state, conn).await.unwrap();
    }
}

/* ── 名字是字节 ───────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn non_utf8_group_and_consumer_names_round_trip_as_bytes() {
    const GROUP: &[u8] = &[0xff, 0x00, b'g'];
    const CONSUMER: &[u8] = &[0x1f, 0x8b, 0x08];
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("bytes");
        cli(&state, conn, &format!("XADD {key} 1-1 f v")).await;
        cli(&state, conn, &format!("XADD {key} 2-1 f v")).await;

        let mut raw = direct(server).await;
        let _: () = redis::cmd("XGROUP")
            .arg("CREATE")
            .arg(&key)
            .arg(GROUP)
            .arg("0")
            .query_async(&mut raw)
            .await
            .unwrap();
        let _: redis::Value = redis::cmd("XREADGROUP")
            .arg("GROUP")
            .arg(GROUP)
            .arg(CONSUMER)
            .arg("COUNT")
            .arg(1)
            .arg("STREAMS")
            .arg(&key)
            .arg(">")
            .query_async(&mut raw)
            .await
            .unwrap();
        // 同组里另一个 UTF-8 消费者，用来确认按消费者筛选真的按字节比较
        let _: redis::Value = redis::cmd("XREADGROUP")
            .arg("GROUP")
            .arg(GROUP)
            .arg("plain")
            .arg("STREAMS")
            .arg(&key)
            .arg(">")
            .query_async(&mut raw)
            .await
            .unwrap();

        let groups = get_stream_groups(&state, conn, &key).await.unwrap();
        assert_eq!(groups.len(), 1, "{server}");
        let name = &groups[0].name;
        assert_eq!(name.text, None, "{server}: 非 UTF-8 不能当文本");
        assert_eq!(name.total_bytes, None, "{server}: 名字不截断");
        // 读到的 base64 原样发回去就能找到这个组
        let group = name.base64.clone().unwrap();
        assert_eq!(STANDARD.decode(&group).unwrap(), GROUP, "{server}");

        let consumers = get_stream_consumers(&state, conn, &key, &group)
            .await
            .unwrap();
        let odd = consumers
            .iter()
            .find(|consumer| consumer.name.text.is_none())
            .expect("the non-UTF-8 consumer");
        let consumer = odd.name.base64.clone().unwrap();
        assert_eq!(STANDARD.decode(&consumer).unwrap(), CONSUMER, "{server}");

        let summary = get_stream_pending_summary(&state, conn, &key, &group)
            .await
            .unwrap();
        assert!(
            summary
                .consumers
                .iter()
                .any(|holder| holder.name.base64.as_deref() == Some(consumer.as_str())),
            "{server}: {summary:?}"
        );

        let mut mine = query("-", 10);
        mine.consumer_base64 = Some(consumer.clone());
        let pending = get_stream_pending(&state, conn, &key, &group, &mine)
            .await
            .unwrap();
        assert_eq!(ids(&pending), ["1-1"], "{server}");
        assert_eq!(
            pending[0].consumer.base64.as_deref(),
            Some(consumer.as_str()),
            "{server}"
        );

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/* ── 最小闲置时间（XPENDING IDLE，6.2） ───────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn idle_filters_on_redis_7() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let conn = &opened.connection_id;
    assert_eq!(
        opened.capabilities[&CapabilityId::XpendingIdle].state,
        CapabilityState::Supported
    );
    let key = test_key("idle-7");
    for ms in 1..=3 {
        cli(&state, conn, &format!("XADD {key} {ms}-1 f v")).await;
    }
    cli(&state, conn, &format!("XGROUP CREATE {key} g 0")).await;
    cli(
        &state,
        conn,
        &format!("XREADGROUP GROUP g old COUNT 2 STREAMS {key} >"),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    cli(
        &state,
        conn,
        &format!("XREADGROUP GROUP g new STREAMS {key} >"),
    )
    .await;
    let group = b64(b"g");

    let mut stale = query("-", 10);
    stale.min_idle_ms = Some(300);
    let entries = get_stream_pending(&state, conn, &key, &group, &stale)
        .await
        .unwrap();
    assert_eq!(ids(&entries), ["1-1", "2-1"]);
    // IDLE 与消费者、续页一起用
    stale.consumer_base64 = Some(b64(b"old"));
    stale.start = "(1-1".into();
    let entries = get_stream_pending(&state, conn, &key, &group, &stale)
        .await
        .unwrap();
    assert_eq!(ids(&entries), ["2-1"]);

    let mut all = query("-", 10);
    all.min_idle_ms = Some(0);
    assert_eq!(
        get_stream_pending(&state, conn, &key, &group, &all)
            .await
            .unwrap()
            .len(),
        3
    );

    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn idle_is_refused_on_redis_5_and_a_wrong_guess_degrades() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_5_PORT").await;
    let conn = &opened.connection_id;
    let capability = opened.capabilities[&CapabilityId::XpendingIdle].clone();
    assert_eq!(capability.state, CapabilityState::Unsupported);
    assert!(!capability.usable);
    assert!(
        capability.reason.contains("需要 Redis 6.2 及以上"),
        "{}",
        capability.reason
    );
    let key = test_key("idle-5");
    seed(&state, conn, &key).await;
    let group = b64(b"g");
    let mut stale = query("-", 10);
    stale.min_idle_ms = Some(0);

    // 入口守卫在发命令之前拦下，原因原样是能力的 reason
    let refused = fault(get_stream_pending(&state, conn, &key, &group, &stale).await);
    assert_eq!(refused.code, "redis.capability_unsupported");
    assert_eq!(refused.message, capability.reason);
    // 不带 IDLE 照常读
    assert_eq!(
        get_stream_pending(&state, conn, &key, &group, &query("-", 10))
            .await
            .unwrap()
            .len(),
        5
    );

    // 判断错了的情形（认不出的兼容实现得 unknown、照常发）：Redis 5 对整条 XPENDING 报语法错误，
    // 本次按能力不足报告并在会话内降级
    {
        let sessions = state.sessions.lock().await;
        sessions.get(conn.as_str()).unwrap().runtime.set_capability(
            CapabilityId::XpendingIdle,
            Capability {
                state: CapabilityState::Unknown,
                usable: true,
                reason: "forced by test".into(),
            },
        );
    }
    let rejected = fault(get_stream_pending(&state, conn, &key, &group, &stale).await);
    assert_eq!(
        rejected.code, "redis.capability_unsupported",
        "{rejected:?}"
    );
    let degraded = {
        let sessions = state.sessions.lock().await;
        sessions
            .get(conn.as_str())
            .unwrap()
            .runtime
            .capability(CapabilityId::XpendingIdle)
    };
    assert_eq!(degraded.state, CapabilityState::Unsupported);
    assert!(!degraded.usable);

    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

/* ── 只读会话 ─────────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn a_readonly_session_reads_groups_and_the_pel() {
    let writer = AppState::default();
    let opened = open(&writer, "TEST_REDIS_PORT").await;
    let key = test_key("readonly");
    seed(&writer, &opened.connection_id, &key).await;

    let state = AppState::default();
    let mut readonly = config("TEST_REDIS_PORT");
    readonly.connection_read_only = Some(true);
    let session = open_connection(&state, readonly).await.unwrap();
    assert!(session.readonly);
    let conn = &session.connection_id;
    let group = b64(b"g");
    assert_eq!(
        get_stream_groups(&state, conn, &key).await.unwrap().len(),
        2
    );
    assert_eq!(
        get_stream_consumers(&state, conn, &key, &group)
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        get_stream_pending_summary(&state, conn, &key, &group)
            .await
            .unwrap()
            .count,
        5
    );
    assert_eq!(
        get_stream_pending(&state, conn, &key, &group, &query("-", 10))
            .await
            .unwrap()
            .len(),
        5
    );
    close_connection(&state, conn).await.unwrap();

    cli(&writer, &opened.connection_id, &format!("DEL {key}")).await;
    close_connection(&writer, &opened.connection_id)
        .await
        .unwrap();
}

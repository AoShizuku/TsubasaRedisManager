//! 经 `start_*` 入口驱动任务主循环的端到端测试。
//!
//! 任务的事件出口是注入的 `TaskEventSink`（命令层把 `redis://task-progress` 包成它）。这里传一个把事件
//! 送进通道的 sink：sink 只由任务自己持有，任务跑完、sink 随之释放，通道关闭就是「任务结束了」。
//! 断言的是主循环本身——分块、翻页、取消、暂停、完成摘要与计数；真实服务端回什么形状，由别的 e2e 文件
//! 直接驱动下面那层来管（`delete_chunk_for_connection`、`apply_ttl_batch`、`scan_one_page*` ……）。
//!
//! `#[tokio::test]` 是单线程运行时：`start_*` spawn 出去的任务要等测试让出执行权才开始跑。
//! 「取消先于第一批」「暂停先于第一页」「会话先于第一批关掉」这几条用例靠的就是这一点。

use base64::Engine;
use serial_test::serial;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tsubasa_redis_manager_lib::error::ErrorCode;
use tsubasa_redis_manager_lib::models::{
    BatchDeleteTaskOptions, BatchTtlTaskOptions, ConnectionConfig, ExportKeysTaskOptions,
    ImportKeysTaskOptions, KeyScanTaskOptions, MemoryAnalysisTaskOptions, RedisValue,
    SubscriptionKind, SubscriptionTaskOptions, TaskEventItem, TaskNotice, TaskProgressEvent,
    TaskStatus, TtlMode,
};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::task::{
    cancel_task, set_task_paused, start_batch_delete_task, start_batch_ttl_task,
    start_bitcount_task, start_export_keys_task, start_import_keys_task, start_load_all_keys_task,
    start_memory_analysis_task, start_monitor_task, start_search_keys_task,
    start_subscription_task, TaskEventSink,
};
use tsubasa_redis_manager_lib::state::AppState;

/// 每个 e2e 文件占一个 db，免得别处留下的 key 拖慢这里的 SCAN
const DB: i64 = 8;

/// 等一个任务结束的上限。本机单机 Redis 上每条用例都远在这之内。
const DEADLINE: Duration = Duration::from_secs(20);

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| panic!("{key} is required (run scripts/dev/e2e.ps1)"))
}

fn config(readonly: bool) -> ConnectionConfig {
    ConnectionConfig {
        host: env("TEST_REDIS_HOST"),
        port: env("TEST_REDIS_PORT").parse().expect("TEST_REDIS_PORT"),
        auth: None,
        username: None,
        db: Some(DB),
        name: Some("task-runs".into()),
        separator: Some(":".into()),
        connection_read_only: Some(readonly),
        cluster: None,
        ssl_options: None,
        ssh_options: None,
        sentinel_options: None,
    }
}

fn cluster_config() -> ConnectionConfig {
    let mut config = config(false);
    config.host = env("PHASE2_HOST");
    config.port = env("PHASE2_CLUSTER_PORT")
        .parse()
        .expect("PHASE2_CLUSTER_PORT");
    // 集群没有 db 的概念
    config.db = None;
    config.cluster = Some(true);
    config.name = Some("task-runs-cluster".into());
    config
}

/// 记录事件的 sink 与它的接收端。sink 交给 `start_*` 之后只有任务持有它。
fn recorder() -> (TaskEventSink, mpsc::UnboundedReceiver<TaskProgressEvent>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let sink: TaskEventSink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    (sink, receiver)
}

/// 收完一个任务剩下的全部事件：任务结束时 sink 随之释放，通道关闭。
async fn until_done(
    receiver: &mut mpsc::UnboundedReceiver<TaskProgressEvent>,
) -> Vec<TaskProgressEvent> {
    tokio::time::timeout(DEADLINE, async {
        let mut events = Vec::new();
        while let Some(event) = receiver.recv().await {
            events.push(event);
        }
        events
    })
    .await
    .expect("the task should finish and release its sink")
}

/// 一直收，直到某个事件带着满足 `wanted` 的条目；`poke` 在每轮等待之前执行一次
/// （Monitor 要有命令可看、订阅要有消息可收，而任务建连是异步的，早发的会落空）。
async fn until_item<F, Fut>(
    receiver: &mut mpsc::UnboundedReceiver<TaskProgressEvent>,
    mut poke: F,
    wanted: impl Fn(&TaskEventItem) -> bool,
) -> TaskProgressEvent
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    tokio::time::timeout(DEADLINE, async {
        loop {
            poke().await;
            if let Ok(event) =
                tokio::time::timeout(Duration::from_millis(100), receiver.recv()).await
            {
                let event = event.expect("the task ended before relaying anything");
                if event.items.iter().any(&wanted) {
                    return event;
                }
            }
        }
    })
    .await
    .expect("the task should relay the item")
}

fn last(events: &[TaskProgressEvent]) -> &TaskProgressEvent {
    events.last().expect("a task always emits its first event")
}

fn counts(event: &TaskProgressEvent) -> (u64, u64, u64) {
    (event.processed, event.succeeded, event.failed)
}

fn b64(key: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(key.as_bytes())
}

/// 事件里的 key 条目：（key、类型、TTL）。fixture 全是 UTF-8 的 key。
fn key_items(events: &[TaskProgressEvent]) -> Vec<(String, Option<String>, Option<i64>)> {
    events
        .iter()
        .flat_map(|event| &event.items)
        .filter_map(|item| match item {
            TaskEventItem::Key { key, key_type, ttl } => Some((
                key.text.clone().expect("fixture keys are UTF-8"),
                key_type.clone(),
                *ttl,
            )),
            _ => None,
        })
        .collect()
}

fn memory_items(events: &[TaskProgressEvent]) -> Vec<(String, u64)> {
    events
        .iter()
        .flat_map(|event| &event.items)
        .filter_map(|item| match item {
            TaskEventItem::Memory { key, size } => {
                Some((key.text.clone().expect("fixture keys are UTF-8"), *size))
            }
            _ => None,
        })
        .collect()
}

fn failed_code(event: &TaskProgressEvent) -> Option<(String, Option<String>)> {
    match &event.notice {
        Some(TaskNotice::Failed { error }) => Some((error.code.clone(), error.detail.clone())),
        _ => None,
    }
}

async fn cli(state: &AppState, id: &str, line: &str) -> Result<RedisValue, String> {
    execute_cli(state, id, line)
        .await
        .map(|result| result.value)
        .map_err(|err| format!("{line}: {err}"))
}

async fn int(state: &AppState, id: &str, line: &str) -> Result<i64, String> {
    match cli(state, id, line).await? {
        RedisValue::Integer(value) => Ok(value),
        other => Err(format!("{line} returned {other:?}")),
    }
}

async fn seed(state: &AppState, id: &str, keys: &[String]) -> Result<(), String> {
    for key in keys {
        cli(state, id, &format!("SET {key} value")).await?;
    }
    Ok(())
}

async fn exists_each(state: &AppState, id: &str, keys: &[String]) -> Result<Vec<i64>, String> {
    let mut found = Vec::new();
    for key in keys {
        found.push(int(state, id, &format!("EXISTS {key}")).await?);
    }
    Ok(found)
}

async fn cleanup(state: &AppState, id: &str, keys: &[String]) {
    for key in keys {
        let _ = execute_cli(state, id, &format!("DEL {key}")).await;
    }
}

fn delete_options(keys: &[String], patterns: Vec<String>, dry_run: bool) -> BatchDeleteTaskOptions {
    BatchDeleteTaskOptions {
        keys_base64: keys.iter().map(|key| b64(key)).collect(),
        patterns,
        dry_run: Some(dry_run),
        count: None,
    }
}

fn ttl_options(keys: &[String], patterns: Vec<String>, dry_run: bool) -> BatchTtlTaskOptions {
    BatchTtlTaskOptions {
        keys_base64: keys.iter().map(|key| b64(key)).collect(),
        patterns,
        mode: TtlMode::Relative,
        value: Some(3600),
        condition: None,
        dry_run: Some(dry_run),
        count: None,
    }
}

/* ── 批量删除 ─────────────────────────────────────────── */

/// 显式列表在前、模式在后，一路做完。`processed - succeeded` 是勾选时还在、删的时候已经不在的
/// key：这个差值不报，真跑不带摘要（doc/backend/tasks.md「批量删除：只报 succeeded」）。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn batch_delete_runs_the_explicit_list_then_each_pattern_to_completion() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let picked = vec![
        format!("runs:del:{token}:picked:1"),
        format!("runs:del:{token}:picked:2"),
    ];
    let vanished = format!("runs:del:{token}:picked:gone");
    let matched = (0..5)
        .map(|index| format!("runs:del:{token}:matched:{index}"))
        .collect::<Vec<_>>();
    let bystander = format!("runs:del:{token}:bystander");
    let all = [picked.clone(), matched.clone(), vec![bystander.clone()]].concat();

    let result = async {
        seed(&state, &id, &all).await?;
        let (sink, mut receiver) = recorder();
        let explicit = [picked.clone(), vec![vanished.clone()]].concat();
        start_batch_delete_task(
            sink,
            &state,
            id.clone(),
            delete_options(
                &explicit,
                vec![format!("runs:del:{token}:matched:*")],
                false,
            ),
        )
        .await
        .map_err(|err| err.to_string())?;
        let events = until_done(&mut receiver).await;
        Ok::<_, String>((events, exists_each(&state, &id, &all).await?))
    }
    .await;

    cleanup(&state, &id, &all).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    let (events, left) = result.expect("the batch delete should run");
    assert_eq!(events[0].status, TaskStatus::Started);
    assert_eq!(events[0].task_type, "batch_delete");
    let end = last(&events);
    assert_eq!(end.status, TaskStatus::Completed);
    // 显式列表 3 个（其中 1 个本来就不在）+ 模式命中 5 个
    assert_eq!(counts(end), (8, 7, 0));
    assert_eq!(end.notice, None);
    assert_eq!(left, [vec![0; 2], vec![0; 5], vec![1]].concat());
}

/// 试算走同一条路径、只是不发写命令：只读会话上放行，真跑被拒、不登记任务。
/// 两个批量任务各自注册成 `*_dry_run`，完成摘要是命中数。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn batch_dry_runs_count_matches_on_a_readonly_session_and_touch_nothing() {
    let state = AppState::default();
    let writer = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let reader = open_connection(&state, config(true))
        .await
        .expect("readonly connection should open");
    assert!(reader.readonly);
    let token = uuid::Uuid::new_v4();
    let keys = (0..4)
        .map(|index| format!("runs:dry:{token}:{index}"))
        .collect::<Vec<_>>();
    let pattern = format!("runs:dry:{token}:*");

    let result = async {
        seed(&state, &writer.connection_id, &keys).await?;

        // 真跑：启动时就拒绝，一个事件都不发
        let (sink, mut receiver) = recorder();
        let delete = start_batch_delete_task(
            sink,
            &state,
            reader.connection_id.clone(),
            delete_options(&[], vec![pattern.clone()], false),
        )
        .await;
        let delete_events = until_done(&mut receiver).await;
        let (sink, mut receiver) = recorder();
        let ttl = start_batch_ttl_task(
            sink,
            &state,
            reader.connection_id.clone(),
            ttl_options(&[], vec![pattern.clone()], false),
        )
        .await;
        let ttl_events = until_done(&mut receiver).await;

        // 试算
        let (sink, mut receiver) = recorder();
        start_batch_delete_task(
            sink,
            &state,
            reader.connection_id.clone(),
            delete_options(&[], vec![pattern.clone()], true),
        )
        .await
        .map_err(|err| err.to_string())?;
        let delete_dry = until_done(&mut receiver).await;
        let (sink, mut receiver) = recorder();
        start_batch_ttl_task(
            sink,
            &state,
            reader.connection_id.clone(),
            ttl_options(&[], vec![pattern.clone()], true),
        )
        .await
        .map_err(|err| err.to_string())?;
        let ttl_dry = until_done(&mut receiver).await;

        let mut ttls = Vec::new();
        for key in &keys {
            ttls.push(int(&state, &writer.connection_id, &format!("TTL {key}")).await?);
        }
        Ok::<_, String>((
            delete.map(|_| ()),
            delete_events,
            ttl.map(|_| ()),
            ttl_events,
            delete_dry,
            ttl_dry,
            exists_each(&state, &writer.connection_id, &keys).await?,
            ttls,
        ))
    }
    .await;

    cleanup(&state, &writer.connection_id, &keys).await;
    close_connection(&state, &reader.connection_id)
        .await
        .expect("connection should close");
    close_connection(&state, &writer.connection_id)
        .await
        .expect("connection should close");

    let (delete, delete_events, ttl, ttl_events, delete_dry, ttl_dry, left, ttls) =
        result.expect("the dry runs should run");
    assert_eq!(
        delete.unwrap_err().code(),
        ErrorCode::ReadonlyWriteRejected,
        "a real batch delete must be refused on a readonly session"
    );
    assert!(delete_events.is_empty(), "a refused task registers nothing");
    assert_eq!(ttl.unwrap_err().code(), ErrorCode::ReadonlyWriteRejected);
    assert!(ttl_events.is_empty());

    assert_eq!(delete_dry[0].task_type, "batch_delete_dry_run");
    assert_eq!(last(&delete_dry).status, TaskStatus::Completed);
    assert_eq!(counts(last(&delete_dry)), (4, 0, 0));
    assert_eq!(
        last(&delete_dry).notice,
        Some(TaskNotice::Matched { keys: 4 })
    );

    assert_eq!(ttl_dry[0].task_type, "batch_ttl_dry_run");
    assert_eq!(last(&ttl_dry).status, TaskStatus::Completed);
    assert_eq!(counts(last(&ttl_dry)), (4, 0, 0));
    assert_eq!(last(&ttl_dry).notice, Some(TaskNotice::Matched { keys: 4 }));

    assert_eq!(left, vec![1; 4], "a dry run must not delete anything");
    assert_eq!(ttls, vec![-1; 4], "a dry run must not set any TTL");
}

/// 取消先于第一批到达：一个都不删，终态是取消。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn a_batch_delete_cancelled_before_its_first_chunk_deletes_nothing() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let keys = (0..3)
        .map(|index| format!("runs:cancel:{token}:{index}"))
        .collect::<Vec<_>>();

    let result = async {
        seed(&state, &id, &keys).await?;
        let (sink, mut receiver) = recorder();
        let started = start_batch_delete_task(
            sink,
            &state,
            id.clone(),
            delete_options(&keys, vec![format!("runs:cancel:{token}:*")], false),
        )
        .await
        .map_err(|err| err.to_string())?;
        // 单线程运行时：任务还没开始跑
        cancel_task(&state, &started.task_id)
            .await
            .map_err(|err| err.to_string())?;
        let events = until_done(&mut receiver).await;
        Ok::<_, String>((events, exists_each(&state, &id, &keys).await?))
    }
    .await;

    cleanup(&state, &id, &keys).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    let (events, left) = result.expect("the cancelled delete should run");
    let end = last(&events);
    assert_eq!(end.status, TaskStatus::Cancelled);
    assert_eq!(counts(end), (0, 0, 0));
    assert_eq!(
        left,
        vec![1; 3],
        "nothing may be deleted after an early cancel"
    );
}

/// 取消晚于最后一批到达时以完成为准：活已经干完了，状态要对得上库里。
///
/// 测试先拿住会话的 executor，任务就停在第一批（也是最后一批）的 `DEL` 上；这时取消，
/// 再放开 executor。中间那个进度事件的状态是「已取消」（计数照常更新），终态是「已完成」。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn a_cancel_that_arrives_during_the_last_chunk_still_completes_the_batch() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let keys = (0..3)
        .map(|index| format!("runs:late:{token}:{index}"))
        .collect::<Vec<_>>();

    let result = async {
        seed(&state, &id, &keys).await?;
        let runtime = state
            .sessions
            .lock()
            .await
            .get(&id)
            .map(|session| session.runtime.clone())
            .ok_or("session should exist")?;
        let executor = runtime.executor.lock().await;
        let (sink, mut receiver) = recorder();
        let started = start_batch_delete_task(
            sink,
            &state,
            id.clone(),
            delete_options(&keys, vec![], false),
        )
        .await
        .map_err(|err| err.to_string())?;
        // 让任务跑到 executor 锁前停下：单线程运行时里，让出一次它就会一直跑到那里
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        cancel_task(&state, &started.task_id)
            .await
            .map_err(|err| err.to_string())?;
        drop(executor);
        let events = until_done(&mut receiver).await;
        Ok::<_, String>((events, exists_each(&state, &id, &keys).await?))
    }
    .await;

    cleanup(&state, &id, &keys).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    let (events, left) = result.expect("the late-cancelled delete should run");
    let statuses = events
        .iter()
        .map(|event| event.status.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        statuses,
        vec![
            TaskStatus::Started,
            TaskStatus::Cancelled,
            TaskStatus::Completed
        ],
        "the chunk in flight lands, then the finished work wins over the cancel"
    );
    assert_eq!(counts(last(&events)), (3, 3, 0));
    assert_eq!(left, vec![0; 3]);
}

/// 会话在第一批之前被关掉：任务判失败，原因是「连接已关闭」，连接 id 不进快照。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn a_batch_delete_whose_session_closes_fails_with_connection_closed() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let key = format!("runs:closed:{token}");

    let (sink, mut receiver) = recorder();
    let started = start_batch_delete_task(
        sink,
        &state,
        id.clone(),
        delete_options(&[key], vec![], false),
    )
    .await;
    // 单线程运行时：任务还没开始跑
    close_connection(&state, &id)
        .await
        .expect("connection should close");
    started.expect("the batch delete should start");
    let events = until_done(&mut receiver).await;

    let end = last(&events);
    assert_eq!(end.status, TaskStatus::Failed);
    assert_eq!(
        failed_code(end),
        Some(("redis.connection_not_found".to_string(), None))
    );
}

/* ── 批量 TTL ─────────────────────────────────────────── */

/// 回 0 的是第三态「未变更」，完成摘要必须把它说出来
/// （doc/backend/tasks.md「批量 TTL：未变更是第三态」）。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn batch_ttl_spells_out_unchanged_keys_and_sets_the_rest() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let picked = vec![
        format!("runs:ttl:{token}:picked:1"),
        format!("runs:ttl:{token}:picked:2"),
    ];
    let vanished = format!("runs:ttl:{token}:picked:gone");
    let matched = (0..3)
        .map(|index| format!("runs:ttl:{token}:matched:{index}"))
        .collect::<Vec<_>>();
    let all = [picked.clone(), matched.clone()].concat();

    let result = async {
        seed(&state, &id, &all).await?;

        // 参数无效时什么都不发：校验在登记任务之前
        let (sink, mut receiver) = recorder();
        let mut invalid = ttl_options(&picked, vec![], false);
        invalid.value = Some(0);
        let refused = start_batch_ttl_task(sink, &state, id.clone(), invalid).await;
        let refused_events = until_done(&mut receiver).await;

        let (sink, mut receiver) = recorder();
        let explicit = [picked.clone(), vec![vanished.clone()]].concat();
        start_batch_ttl_task(
            sink,
            &state,
            id.clone(),
            ttl_options(
                &explicit,
                vec![format!("runs:ttl:{token}:matched:*")],
                false,
            ),
        )
        .await
        .map_err(|err| err.to_string())?;
        let events = until_done(&mut receiver).await;
        let mut ttls = Vec::new();
        for key in &all {
            ttls.push(int(&state, &id, &format!("TTL {key}")).await?);
        }
        Ok::<_, String>((refused.map(|_| ()), refused_events, events, ttls))
    }
    .await;

    cleanup(&state, &id, &all).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    let (refused, refused_events, events, ttls) = result.expect("the batch TTL should run");
    assert_eq!(refused.unwrap_err().code(), ErrorCode::TtlRelativeTooShort);
    assert!(refused_events.is_empty());

    assert_eq!(events[0].task_type, "batch_ttl");
    let end = last(&events);
    assert_eq!(end.status, TaskStatus::Completed);
    assert_eq!(counts(end), (6, 5, 0));
    assert_eq!(
        end.notice,
        Some(TaskNotice::TtlApplied {
            succeeded: 5,
            unchanged: 1,
            failed: 0,
        })
    );
    for (key, ttl) in all.iter().zip(ttls) {
        assert!(
            (1..=3600).contains(&ttl),
            "{key} should carry the new TTL, got {ttl}"
        );
    }
}

/* ── 扫描任务 ─────────────────────────────────────────── */

/// 逐页扫到游标归零，每页的 key 带类型（`withTtl` 时带 TTL）流式交回；计数是已返回的 key 数，
/// 近似进度单调不减、收在 1.0（doc/backend/tasks.md「扫描任务：只报命中数」）。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn a_scan_task_streams_every_match_with_its_type_and_ends_at_full_progress() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let strings = (0..25)
        .map(|index| format!("runs:scan:{token}:s:{index}"))
        .collect::<Vec<_>>();
    let hash = format!("runs:scan:{token}:h");
    let outsider = format!("runs:other:{token}");
    let all = [strings.clone(), vec![hash.clone(), outsider.clone()]].concat();

    let result = async {
        seed(&state, &id, &strings).await?;
        seed(&state, &id, std::slice::from_ref(&outsider)).await?;
        cli(&state, &id, &format!("HSET {hash} field value")).await?;
        let mut runs = Vec::new();
        for load_all in [false, true] {
            let (sink, mut receiver) = recorder();
            let options = KeyScanTaskOptions {
                pattern: Some(format!("runs:scan:{token}:*")),
                // 小 COUNT：要翻好几页
                count: Some(5),
                with_ttl: Some(true),
            };
            if load_all {
                start_load_all_keys_task(sink, &state, id.clone(), options).await
            } else {
                start_search_keys_task(sink, &state, id.clone(), options).await
            }
            .map_err(|err| err.to_string())?;
            runs.push(until_done(&mut receiver).await);
        }
        Ok::<_, String>(runs)
    }
    .await;

    cleanup(&state, &id, &all).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    let runs = result.expect("the scan tasks should run");
    for (events, task_type) in runs.iter().zip(["search_keys", "load_all_keys"]) {
        assert_eq!(events[0].task_type, task_type);
        let end = last(events);
        assert_eq!(end.status, TaskStatus::Completed, "{task_type}");

        let items = key_items(events);
        assert_eq!(
            end.processed,
            items.len() as u64,
            "{task_type}: processed counts returned keys"
        );
        assert_eq!(end.succeeded, end.processed);
        assert_eq!(end.total, None, "a MATCH scan has no denominator");

        let mut found = items.clone();
        found.sort();
        found.dedup();
        let mut expected = strings
            .iter()
            .map(|key| (key.clone(), Some("string".to_string()), Some(-1)))
            .chain([(hash.clone(), Some("hash".to_string()), Some(-1))])
            .collect::<Vec<_>>();
        expected.sort();
        assert_eq!(
            found, expected,
            "{task_type}: every match, typed, with its TTL"
        );

        let estimates = events
            .iter()
            .filter(|event| event.status == TaskStatus::Progress)
            .map(|event| {
                event
                    .estimated_progress
                    .expect("a scan page carries an estimate")
            })
            .collect::<Vec<_>>();
        assert!(
            estimates.len() > 1,
            "{task_type}: the fixture should span several pages"
        );
        assert!(
            estimates.windows(2).all(|pair| pair[0] <= pair[1]),
            "{task_type}: the estimate must not regress: {estimates:?}"
        );
        assert_eq!(estimates.last(), Some(&1.0));
        assert_eq!(end.estimated_progress, Some(1.0));
    }
}

/// 暂停在页间等待、不发事件，恢复后接着扫完；暂停中取消照常生效。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn a_paused_scan_waits_until_resumed_and_a_cancel_during_the_pause_still_lands() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let keys = (0..3)
        .map(|index| format!("runs:pause:{token}:{index}"))
        .collect::<Vec<_>>();
    let options = || KeyScanTaskOptions {
        pattern: Some(format!("runs:pause:{token}:*")),
        count: None,
        with_ttl: None,
    };

    let result = async {
        seed(&state, &id, &keys).await?;

        let (sink, mut receiver) = recorder();
        let resumed = start_search_keys_task(sink, &state, id.clone(), options())
            .await
            .map_err(|err| err.to_string())?;
        // 单线程运行时：任务还没开始跑，第一页之前就停住
        set_task_paused(&state, &resumed.task_id, true)
            .await
            .map_err(|err| err.to_string())?;
        let first = receiver.recv().await.ok_or("the first event")?;
        let quiet = tokio::time::timeout(Duration::from_millis(400), receiver.recv())
            .await
            .is_err();
        set_task_paused(&state, &resumed.task_id, false)
            .await
            .map_err(|err| err.to_string())?;
        let resumed_events = until_done(&mut receiver).await;

        let (sink, mut receiver) = recorder();
        let cancelled = start_search_keys_task(sink, &state, id.clone(), options())
            .await
            .map_err(|err| err.to_string())?;
        set_task_paused(&state, &cancelled.task_id, true)
            .await
            .map_err(|err| err.to_string())?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel_task(&state, &cancelled.task_id)
            .await
            .map_err(|err| err.to_string())?;
        let cancelled_events = until_done(&mut receiver).await;
        Ok::<_, String>((first, quiet, resumed_events, cancelled_events))
    }
    .await;

    cleanup(&state, &id, &keys).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    let (first, quiet, resumed, cancelled) = result.expect("the paused scans should run");
    assert_eq!(first.status, TaskStatus::Started);
    assert!(quiet, "a paused scan must not emit anything");
    assert_eq!(last(&resumed).status, TaskStatus::Completed);
    assert_eq!(key_items(&resumed).len(), 3);

    assert_eq!(last(&cancelled).status, TaskStatus::Cancelled);
    assert!(
        key_items(&cancelled).is_empty(),
        "a scan cancelled while paused scans nothing"
    );
}

/* ── 内存分析 ─────────────────────────────────────────── */

/// 逐个 key 量 `MEMORY USAGE`，按 `minSize` 筛、到 `maxResults` 为止；`maxResults` 为 0 时什么都不量。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn memory_analysis_measures_each_match_and_honors_the_filter_and_the_limit() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let keys = (0..4)
        .map(|index| format!("runs:mem:{token}:{index}"))
        .collect::<Vec<_>>();
    let options = |min_size: Option<u64>, max_results: Option<usize>| MemoryAnalysisTaskOptions {
        pattern: Some(format!("runs:mem:{token}:*")),
        count: None,
        min_size,
        max_results,
    };

    let result = async {
        for (index, key) in keys.iter().enumerate() {
            cli(
                &state,
                &id,
                &format!("SET {key} {}", "x".repeat(10usize.pow(index as u32 + 1))),
            )
            .await?;
        }
        let mut runs = Vec::new();
        for (min_size, max_results) in [
            (None, None),
            (None, Some(2)),
            (Some(100_000_000), None),
            (None, Some(0)),
        ] {
            let (sink, mut receiver) = recorder();
            start_memory_analysis_task(sink, &state, id.clone(), options(min_size, max_results))
                .await
                .map_err(|err| err.to_string())?;
            runs.push(until_done(&mut receiver).await);
        }
        Ok::<_, String>(runs)
    }
    .await;

    cleanup(&state, &id, &keys).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    let runs = result.expect("the memory analyses should run");
    for events in &runs {
        assert_eq!(events[0].task_type, "memory_analysis");
        assert_eq!(last(events).status, TaskStatus::Completed);
        assert_eq!(last(events).notice, None);
    }

    let mut every = memory_items(&runs[0]);
    every.sort();
    assert_eq!(
        every.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>(),
        keys
    );
    assert!(every.iter().all(|(_, size)| *size > 0), "{every:?}");
    assert_eq!(counts(last(&runs[0])), (4, 4, 0));

    assert_eq!(memory_items(&runs[1]).len(), 2, "maxResults caps the items");

    assert!(
        memory_items(&runs[2]).is_empty(),
        "minSize filters items out"
    );
    assert_eq!(
        counts(last(&runs[2])),
        (4, 4, 0),
        "filtered keys are still measured"
    );

    assert!(memory_items(&runs[3]).is_empty());
    assert_eq!(counts(last(&runs[3])), (0, 0, 0));
}

/* ── 位图计数 ─────────────────────────────────────────── */

/// 块数事先知道，`total` 是总块数；结果只在完成事件里（`TaskEventItem::BitCount`）。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn a_bitcount_task_counts_chunk_by_chunk_and_reports_the_result_on_completion() {
    const MIB: u64 = 1024 * 1024;
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let key = format!("runs:bits:{}", uuid::Uuid::new_v4());

    let result = async {
        // 2 MiB + 1 字节：三块，最后一块只有一个字节
        cli(&state, &id, &format!("SETBIT {key} {} 1", 2 * MIB * 8 + 5)).await?;
        cli(&state, &id, &format!("SETBIT {key} 3 1")).await?;
        let (sink, mut receiver) = recorder();
        start_bitcount_task(sink, &state, id.clone(), key.clone().into_bytes())
            .await
            .map_err(|err| err.to_string())?;
        Ok::<_, String>(until_done(&mut receiver).await)
    }
    .await;

    cleanup(&state, &id, std::slice::from_ref(&key)).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    let events = result.expect("the bitcount task should run");
    assert_eq!(events[0].task_type, "bitcount");
    let end = last(&events);
    assert_eq!(end.status, TaskStatus::Completed);
    assert_eq!(end.total, Some(3));
    assert_eq!(counts(end), (3, 3, 0));
    assert_eq!(end.notice, None);
    assert_eq!(
        end.items,
        vec![TaskEventItem::BitCount {
            ones: 2,
            bytes: 2 * MIB + 1
        }]
    );
}

/* ── 导出与导入 ───────────────────────────────────────── */

/// 导出写完改名落地、导入逐行 `RESTORE`：任务外壳的首个与完成事件都带文件路径，
/// 导入不覆盖时已存在的 key 记「已跳过」进摘要。只读会话上导出照常、导入拒绝。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn export_and_import_tasks_carry_the_file_and_finish_with_their_counts() {
    let state = AppState::default();
    let writer = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let reader = open_connection(&state, config(true))
        .await
        .expect("readonly connection should open");
    let token = uuid::Uuid::new_v4();
    let keys = (0..3)
        .map(|index| format!("runs:transfer:{token}:{index}"))
        .collect::<Vec<_>>();
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("dump.csv").to_string_lossy().into_owned();

    let result = async {
        seed(&state, &writer.connection_id, &keys).await?;
        let (sink, mut receiver) = recorder();
        start_export_keys_task(
            sink,
            &state,
            reader.connection_id.clone(),
            ExportKeysTaskOptions {
                keys_base64: vec![],
                patterns: vec![format!("runs:transfer:{token}:*")],
                output_path: path.clone(),
                count: None,
            },
        )
        .await
        .map_err(|err| err.to_string())?;
        let exported = until_done(&mut receiver).await;

        cli(&state, &writer.connection_id, &format!("DEL {}", keys[0])).await?;
        let import = |replace| ImportKeysTaskOptions {
            file_path: path.clone(),
            replace,
        };
        let (sink, mut receiver) = recorder();
        let refused =
            start_import_keys_task(sink, &state, reader.connection_id.clone(), import(false)).await;
        let refused_events = until_done(&mut receiver).await;
        let (sink, mut receiver) = recorder();
        start_import_keys_task(sink, &state, writer.connection_id.clone(), import(false))
            .await
            .map_err(|err| err.to_string())?;
        let imported = until_done(&mut receiver).await;
        Ok::<_, String>((
            exported,
            refused.map(|_| ()),
            refused_events,
            imported,
            exists_each(&state, &writer.connection_id, &keys).await?,
        ))
    }
    .await;

    cleanup(&state, &writer.connection_id, &keys).await;
    close_connection(&state, &reader.connection_id)
        .await
        .expect("connection should close");
    close_connection(&state, &writer.connection_id)
        .await
        .expect("connection should close");

    let (exported, refused, refused_events, imported, left) =
        result.expect("export and import should run");
    let file = vec![TaskEventItem::File { path: path.clone() }];

    assert_eq!(exported[0].task_type, "export_keys");
    assert_eq!(exported[0].items, file);
    let end = last(&exported);
    assert_eq!(end.status, TaskStatus::Completed);
    assert_eq!(end.items, file);
    assert_eq!(counts(end), (3, 3, 0));
    assert_eq!(end.notice, None);

    assert_eq!(
        refused.unwrap_err().code(),
        ErrorCode::ReadonlyWriteRejected
    );
    assert!(refused_events.is_empty());

    assert_eq!(imported[0].task_type, "import_keys");
    assert_eq!(imported[0].items, file);
    let end = last(&imported);
    assert_eq!(end.status, TaskStatus::Completed);
    assert_eq!(end.items, file);
    assert_eq!(counts(end), (3, 1, 0));
    assert_eq!(
        end.notice,
        Some(TaskNotice::ImportedKeys {
            succeeded: 1,
            skipped: 2,
            failed: 0,
            first_failure: None,
        })
    );
    assert_eq!(
        left,
        vec![1; 3],
        "the deleted key is restored, the others untouched"
    );
}

/* ── Monitor 与订阅 ───────────────────────────────────── */

/// Monitor 把每条命令解析成一个条目交回，直到取消。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn monitor_relays_commands_until_cancelled() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4().to_string();

    let (sink, mut receiver) = recorder();
    let started = start_monitor_task(sink, &state, id.clone())
        .await
        .expect("the monitor should start");
    let first = receiver.recv().await.expect("the first event");
    let relayed = until_item(
        &mut receiver,
        || async {
            let _ = execute_cli(&state, &id, &format!("ECHO {token}")).await;
        },
        |item| matches!(item, TaskEventItem::Monitor { args, .. } if args.contains(&token)),
    )
    .await;
    cancel_task(&state, &started.task_id)
        .await
        .expect("the monitor should cancel");
    let rest = until_done(&mut receiver).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    assert_eq!(first.task_type, "monitor");
    assert_eq!(first.status, TaskStatus::Started);
    assert_eq!(relayed.status, TaskStatus::Progress);
    assert!(relayed.processed >= 1);
    assert_eq!(relayed.processed, relayed.succeeded);
    assert_eq!(last(&rest).status, TaskStatus::Cancelled);
}

/// 订阅与模式订阅把每条消息交回（模式订阅带上命中的模式），直到取消。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn subscriptions_relay_messages_until_cancelled() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let channel = format!("runs:chan:{token}:a");
    let pattern = format!("runs:chan:{token}:*");

    for (kind, task_type, expected_pattern) in [
        (SubscriptionKind::Subscribe, "subscribe", None),
        (
            SubscriptionKind::Psubscribe,
            "psubscribe",
            Some(pattern.clone()),
        ),
    ] {
        let (sink, mut receiver) = recorder();
        let started = start_subscription_task(
            sink,
            &state,
            id.clone(),
            SubscriptionTaskOptions {
                kind,
                channels: vec![channel.clone()],
                patterns: vec![pattern.clone()],
            },
        )
        .await
        .expect("the subscription should start");
        let first = receiver.recv().await.expect("the first event");
        let relayed = until_item(
            &mut receiver,
            || async {
                let _ = execute_cli(&state, &id, &format!("PUBLISH {channel} hello")).await;
            },
            |item| matches!(item, TaskEventItem::PubSubMessage { .. }),
        )
        .await;
        cancel_task(&state, &started.task_id)
            .await
            .expect("the subscription should cancel");
        let rest = until_done(&mut receiver).await;

        assert_eq!(first.task_type, task_type);
        assert_eq!(
            relayed.items[0],
            TaskEventItem::PubSubMessage {
                channel: channel.clone(),
                pattern: expected_pattern,
                message: "hello".into(),
            },
            "{task_type}"
        );
        assert_eq!(last(&rest).status, TaskStatus::Cancelled, "{task_type}");
    }
    close_connection(&state, &id)
        .await
        .expect("connection should close");
}

/// 集群会话开不了专用连接：任务在建连这一步判失败，原因是那个错误的句子。
#[tokio::test]
#[serial]
#[ignore = "requires a Redis cluster"]
async fn monitor_and_subscriptions_on_a_cluster_session_fail_in_setup() {
    let state = AppState::default();
    let opened = open_connection(&state, cluster_config())
        .await
        .expect("cluster connection should open");
    let id = opened.connection_id.clone();

    let (sink, mut receiver) = recorder();
    start_monitor_task(sink, &state, id.clone())
        .await
        .expect("the monitor should start");
    let monitor = until_done(&mut receiver).await;
    let (sink, mut receiver) = recorder();
    start_subscription_task(
        sink,
        &state,
        id.clone(),
        SubscriptionTaskOptions {
            kind: SubscriptionKind::Subscribe,
            channels: vec!["runs:cluster".into()],
            patterns: vec![],
        },
    )
    .await
    .expect("the subscription should start");
    let subscription = until_done(&mut receiver).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");

    for events in [monitor, subscription] {
        assert_eq!(events.len(), 2, "{events:?}");
        let end = last(&events);
        assert_eq!(end.status, TaskStatus::Failed);
        assert_eq!(
            failed_code(end).map(|(code, _)| code),
            Some("redis.dedicated_cluster_unsupported".to_string())
        );
    }
}

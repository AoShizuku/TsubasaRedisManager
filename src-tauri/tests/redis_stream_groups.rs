//! Stream 消费组与 PEL 的端到端测试：读取（XINFO GROUPS / CONSUMERS、XPENDING 汇总与明细）、
//! 确认与认领（XACK、XCLAIM … JUSTID）、组管理（XGROUP CREATE / DESTROY / SETID / DELCONSUMER）
//! 恢复（XAUTOCLAIM … JUSTID、XNACK），以及带引用策略的删除（XACKDEL、XDELEX、XTRIM 的 KEEPREF / DELREF / ACKED）。
//! 默认忽略，由 npm run e2e 运行。
//!
//! 纯函数部分（回复解析、命令拼装、开区间换算、分块）在 `services/values/stream_groups.rs` 与 `stream_pel.rs` 有单元测试；
//! 这里验的是只有真实服务端才说得清的事：各版本 XINFO 多出哪些字段、空 PEL 的汇总形状、
//! 续页在不认 `(` 的 Redis 5 上照样走通、非 UTF-8 的组名与消费者名原样往返、最小闲置筛选的扫描上限与
//! 已释放条目的判法、
//! 认领已删除条目与建出消费者的版本差异。
//! 凡是两个版本都该成立的，Redis 7（`TEST_REDIS_PORT`）与 Redis 5（`TEST_REDIS_5_PORT`）各跑一次；
//! Redis 5 没有的命令（XAUTOCLAIM 6.2、XNACK 8.8、XACKDEL / XDELEX 8.2）在 Redis 7 / Redis 8（`TEST_REDIS_8_PORT`）上跑；
//! XACKDEL / XDELEX 另在 Valkey 9.2（`TEST_VALKEY_9_PORT`）上跑一次。

use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serial_test::serial;
use tsubasa_redis_manager_lib::error::{AppError, AppErrorPayload, AppResult};
use tsubasa_redis_manager_lib::models::{
    ConnectionConfig, ConnectionOpened, RedisText, RedisValue,
};
use tsubasa_redis_manager_lib::services::capabilities::{
    Capability, CapabilityId, CapabilityState, ServerFlavor,
};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::values::{
    get_stream_consumers, get_stream_groups, get_stream_pending, get_stream_pending_summary,
    stream_ack, stream_ack_delete, stream_autoclaim, stream_claim, stream_create_group,
    stream_delete_consumer, stream_delete_ex, stream_destroy_group, stream_nack,
    stream_set_group_id, stream_trim, StreamDeleteOutcome, StreamGroup, StreamNackMode,
    StreamPendingEntry, StreamPendingQuery, StreamRefPolicy, StreamTrimStrategy,
};
use tsubasa_redis_manager_lib::state::AppState;

const SERVERS: [&str; 2] = ["TEST_REDIS_PORT", "TEST_REDIS_5_PORT"];

fn port(port_var: &str) -> u16 {
    std::env::var(port_var)
        .unwrap_or_else(|_| panic!("{port_var} is required (run npm run e2e)"))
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

/// `require` 拒绝时的 args：能力 id 加上它的理由，前端据此说出和置灰时同一句话。
fn refused_args(
    capability: CapabilityId,
    reason: &tsubasa_redis_manager_lib::services::capabilities::CapabilityReason,
) -> tsubasa_redis_manager_lib::error::ErrorArgs {
    let mut args = reason.error_args();
    args.insert("capability".into(), capability.as_str().into());
    args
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
#[ignore = "requires the e2e.mjs server matrix"]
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
#[ignore = "requires the e2e.mjs server matrix"]
async fn pel_pages_resume_exclusively_and_filter_by_consumer() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("pages");
        seed(&state, conn, &key).await;
        let group = b64(b"g");

        // 续页从 `next` 开排他：Redis 5 不认 `(`，后端换成相邻 ID。不筛闲置时一页就是一条命令，
        // 满页的 `next` 是最后一条，回得不满（区间扫完）才是 None
        let mut seen = Vec::new();
        let mut start = "-".to_string();
        let mut calls = 0;
        loop {
            calls += 1;
            let page = get_stream_pending(&state, conn, &key, &group, &query(&start, 2))
                .await
                .unwrap_or_else(|err| panic!("{server}: XPENDING from {start} failed: {err:?}"));
            assert!(page.entries.len() <= 2, "{server}");
            if let Some(next) = &page.next {
                assert_eq!(
                    Some(next),
                    page.entries.last().map(|entry| &entry.id),
                    "{server}"
                );
            }
            seen.extend(page.entries);
            let Some(next) = page.next else { break };
            start = format!("({next}");
        }
        assert_eq!(calls, 3, "{server}");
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
        assert_eq!(ids(&bob.entries), ["4-1", "5-1"], "{server}");
        assert_eq!(bob.next, None, "{server}");
        by_bob.start = "(4-1".into();
        let bob = get_stream_pending(&state, conn, &key, &group, &by_bob)
            .await
            .unwrap();
        assert_eq!(ids(&bob.entries), ["5-1"], "{server}");

        // 再投递一次：投递次数加一
        cli(&state, conn, &format!("XCLAIM {key} g carol 0 1-1")).await;
        let first = get_stream_pending(&state, conn, &key, &group, &query("-", 1))
            .await
            .unwrap()
            .entries;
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
#[ignore = "requires the e2e.mjs server matrix"]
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
#[ignore = "requires the e2e.mjs server matrix"]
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
            .unwrap()
            .entries;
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

/* ── 最小闲置时间（后端筛，不发 XPENDING IDLE） ─────────── */

/// 最小闲置在后端筛：不依赖 6.2 的 `IDLE`，Redis 5 上照样能用。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn idle_filters_on_every_version() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("idle");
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
        let page = get_stream_pending(&state, conn, &key, &group, &stale)
            .await
            .unwrap_or_else(|err| panic!("{server}: {err:?}"));
        assert_eq!(ids(&page.entries), ["1-1", "2-1"], "{server}");
        assert_eq!(page.next, None, "{server}");
        // 与消费者、续页一起用
        stale.consumer_base64 = Some(b64(b"old"));
        stale.start = "(1-1".into();
        let page = get_stream_pending(&state, conn, &key, &group, &stale)
            .await
            .unwrap();
        assert_eq!(ids(&page.entries), ["2-1"], "{server}");
        // 凑满一页就停：`next` 是凑满的那一条，后面还没看
        let mut one = query("-", 1);
        one.min_idle_ms = Some(300);
        let page = get_stream_pending(&state, conn, &key, &group, &one)
            .await
            .unwrap();
        assert_eq!(ids(&page.entries), ["1-1"], "{server}");
        assert_eq!(page.next.as_deref(), Some("1-1"), "{server}");

        // 0 与不筛等价
        let mut all = query("-", 10);
        all.min_idle_ms = Some(0);
        assert_eq!(
            get_stream_pending(&state, conn, &key, &group, &all)
                .await
                .unwrap()
                .entries
                .len(),
            3,
            "{server}"
        );

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/// 满足条件的稀疏时，一次调用扫到上限（10,000 行）就停，带回 `next` 让前端接着读 ——
/// 页可能是空的，「没读完」只看 `next`。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn a_sparse_idle_filter_stops_at_the_scan_limit_and_resumes_from_next() {
    const TOTAL: usize = 10_050;
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let conn = &opened.connection_id;
    let key = test_key("idle-sparse");
    let mut raw = direct("TEST_REDIS_PORT").await;
    let mut pipe = redis::pipe();
    for ms in 1..=TOTAL {
        pipe.cmd("XADD")
            .arg(&key)
            .arg(format!("{ms}-1"))
            .arg("f")
            .arg("v")
            .ignore();
    }
    let _: () = pipe.query_async(&mut raw).await.unwrap();
    cli(&state, conn, &format!("XGROUP CREATE {key} g 0")).await;
    let _: redis::Value = redis::cmd("XREADGROUP")
        .arg("GROUP")
        .arg("g")
        .arg("old")
        .arg("COUNT")
        .arg(TOTAL)
        .arg("STREAMS")
        .arg(&key)
        .arg(">")
        .query_async(&mut raw)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    // 除了最后三条，都认领一次把闲置清零：满足条件的只剩扫描上限之外的三条
    let fresh: Vec<String> = (1..=TOTAL - 3).map(|ms| format!("{ms}-1")).collect();
    for chunk in fresh.chunks(1_000) {
        let _: redis::Value = redis::cmd("XCLAIM")
            .arg(&key)
            .arg("g")
            .arg("old")
            .arg(0)
            .arg(chunk)
            .arg("JUSTID")
            .query_async(&mut raw)
            .await
            .unwrap();
    }
    let group = b64(b"g");
    let mut stale = query("-", 100);
    stale.min_idle_ms = Some(300);

    let first = get_stream_pending(&state, conn, &key, &group, &stale)
        .await
        .unwrap();
    assert!(first.entries.is_empty(), "{:?}", ids(&first.entries));
    assert_eq!(first.next.as_deref(), Some("10000-1"));

    stale.start = format!("({}", first.next.unwrap());
    let second = get_stream_pending(&state, conn, &key, &group, &stale)
        .await
        .unwrap();
    assert_eq!(ids(&second.entries), ["10048-1", "10049-1", "10050-1"]);
    assert_eq!(second.next, None);

    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

/// 被 XNACK 释放的条目（闲置回 -1）满足任何最小闲置，与服务端 `XPENDING … IDLE` 的判法一致
/// （它拿「现在 − 最后投递时间」比，释放把最后投递时间置成了 0）。XNACK 是 Redis 8.8 加的。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn released_entries_pass_any_idle_filter_like_the_server_does() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_8_PORT").await;
    let conn = &opened.connection_id;
    let key = test_key("idle-released");
    seed(&state, conn, &key).await;
    let group = b64(b"g");
    stream_nack(
        &state,
        conn,
        &key,
        &group,
        &id_list(&["2-1"]),
        StreamNackMode::Fail,
    )
    .await
    .unwrap();

    let mut far = query("-", 10);
    far.min_idle_ms = Some(999_999_999);
    let page = get_stream_pending(&state, conn, &key, &group, &far)
        .await
        .unwrap();
    assert_eq!(ids(&page.entries), ["2-1"]);
    assert_eq!(page.entries[0].idle_ms, -1);
    // 对照服务端自己的 IDLE：同一个阈值回同一批
    let server = cli(
        &state,
        conn,
        &format!("XPENDING {key} g IDLE 999999999 - + 10"),
    )
    .await;
    let RedisValue::Array(rows) = server else {
        panic!("XPENDING IDLE reply: {server:?}")
    };
    assert_eq!(rows.len(), 1, "{rows:?}");

    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

/* ── 只读会话 ─────────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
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
            .entries
            .len(),
        5
    );
    close_connection(&state, conn).await.unwrap();

    cli(&writer, &opened.connection_id, &format!("DEL {key}")).await;
    close_connection(&writer, &opened.connection_id)
        .await
        .unwrap();
}

/* ── 确认与认领（XACK、XCLAIM … JUSTID） ─────────────── */

/// 整个 PEL（测试里都不到 1000 条，一页读完）。
async fn pel(state: &AppState, conn: &str, key: &str, group: &str) -> Vec<StreamPendingEntry> {
    get_stream_pending(state, conn, key, group, &query("-", 1_000))
        .await
        .unwrap_or_else(|err| panic!("XPENDING failed: {err:?}"))
        .entries
}

fn owners(entries: &[StreamPendingEntry]) -> Vec<(&str, &str)> {
    entries
        .iter()
        .map(|entry| (entry.id.as_str(), text(&entry.consumer)))
        .collect()
}

async fn consumer_names(state: &AppState, conn: &str, key: &str, group: &str) -> Vec<String> {
    get_stream_consumers(state, conn, key, group)
        .await
        .unwrap_or_else(|err| panic!("XINFO CONSUMERS failed: {err:?}"))
        .iter()
        .map(|consumer| text(&consumer.name).to_string())
        .collect()
}

fn id_list(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn ack_counts_only_what_left_the_pel() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("ack");
        seed(&state, conn, &key).await;
        let group = b64(b"g");

        // 9-9 从未投递过，不在 PEL 里，不计
        let acked = stream_ack(&state, conn, &key, &group, &id_list(&["1-1", "2-1", "9-9"]))
            .await
            .unwrap_or_else(|err| panic!("{server}: XACK failed: {err:?}"));
        assert_eq!(acked, 2, "{server}");
        // 重复确认：已经不在 PEL 里，计 0、不报错
        let again = stream_ack(&state, conn, &key, &group, &id_list(&["1-1"]))
            .await
            .unwrap();
        assert_eq!(again, 0, "{server}");
        assert_eq!(
            ids(&pel(&state, conn, &key, &group).await),
            ["3-1", "4-1", "5-1"],
            "{server}"
        );
        let consumers = get_stream_consumers(&state, conn, &key, &group)
            .await
            .unwrap();
        let pending: Vec<(&str, u64)> = consumers
            .iter()
            .map(|consumer| (text(&consumer.name), consumer.pending))
            .collect();
        assert_eq!(pending, [("alice", 1), ("bob", 2)], "{server}");

        // 条目已被删掉的也能确认：XACK 只动 PEL，不看条目在不在
        cli(&state, conn, &format!("XDEL {key} 3-1")).await;
        let deleted = stream_ack(&state, conn, &key, &group, &id_list(&["3-1"]))
            .await
            .unwrap();
        assert_eq!(deleted, 1, "{server}");

        // 组不存在时 XACK 回 0 而不报错（XCLAIM 报 NOGROUP）：前端靠确认后重读组表认出来
        let nope = stream_ack(&state, conn, &key, &b64(b"nope"), &id_list(&["4-1"]))
            .await
            .unwrap();
        assert_eq!(nope, 0, "{server}");
        assert_eq!(
            stream_ack(&state, conn, &key, &group, &[]).await.unwrap(),
            0,
            "{server}"
        );

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn claim_moves_ownership_without_counting_a_delivery() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("claim");
        seed(&state, conn, &key).await;
        let group = b64(b"g");
        let bob = b64(b"bob");

        let claimed = stream_claim(
            &state,
            conn,
            &key,
            &group,
            &bob,
            0,
            &id_list(&["1-1", "2-1"]),
        )
        .await
        .unwrap_or_else(|err| panic!("{server}: XCLAIM failed: {err:?}"));
        assert_eq!(claimed, ["1-1", "2-1"], "{server}");
        let entries = pel(&state, conn, &key, &group).await;
        assert_eq!(
            owners(&entries),
            [
                ("1-1", "bob"),
                ("2-1", "bob"),
                ("3-1", "alice"),
                ("4-1", "bob"),
                ("5-1", "bob")
            ],
            "{server}"
        );
        // JUSTID：管理员挪一次不算一次投递
        for entry in &entries {
            assert_eq!(entry.deliveries, 1, "{server}: {entry:?}");
        }

        // 闲置不足 min-idle 的不认领；不在 PEL 的不认领
        let fresh = stream_claim(
            &state,
            conn,
            &key,
            &group,
            &bob,
            3_600_000,
            &id_list(&["3-1"]),
        )
        .await
        .unwrap();
        assert!(fresh.is_empty(), "{server}: {fresh:?}");
        let unknown = stream_claim(&state, conn, &key, &group, &bob, 0, &id_list(&["9-9"]))
            .await
            .unwrap();
        assert!(unknown.is_empty(), "{server}: {unknown:?}");
        assert_eq!(
            text(&pel(&state, conn, &key, &group).await[2].consumer),
            "alice",
            "{server}"
        );

        // 乐观检查：按读到的闲置时间认领，读完之后被别人认领过（闲置清零）就认领不到
        tokio::time::sleep(Duration::from_millis(300)).await;
        let seen = pel(&state, conn, &key, &group).await;
        let idle = seen[2].idle_ms as u64;
        // 不断言 ≥ 300：容器里的时钟与本机的睡眠计时对不齐，实测会读到 29x。只要明显大于清零后的读数
        assert!(idle >= 100, "{server}: {idle}");
        cli(&state, conn, &format!("XCLAIM {key} g dave 0 3-1 JUSTID")).await;
        let late = stream_claim(&state, conn, &key, &group, &bob, idle, &id_list(&["3-1"]))
            .await
            .unwrap();
        assert!(late.is_empty(), "{server}: {late:?}");
        assert_eq!(
            text(&pel(&state, conn, &key, &group).await[2].consumer),
            "dave",
            "{server}"
        );

        // 认领给一个新名字会建出这个消费者
        let carol = stream_claim(
            &state,
            conn,
            &key,
            &group,
            &b64(b"carol"),
            0,
            &id_list(&["3-1"]),
        )
        .await
        .unwrap();
        assert_eq!(carol, ["3-1"], "{server}");
        assert!(
            consumer_names(&state, conn, &key, &group)
                .await
                .contains(&"carol".to_string()),
            "{server}"
        );

        // 组或 key 不存在：XCLAIM 报 NOGROUP，翻译成 stream_no_group
        let gone = fault(
            stream_claim(
                &state,
                conn,
                &key,
                &b64(b"nope"),
                &bob,
                0,
                &id_list(&["1-1"]),
            )
            .await,
        );
        assert_eq!(gone.code, "redis.stream_no_group", "{server}: {gone:?}");
        let empty =
            fault(stream_claim(&state, conn, &key, &group, &b64(b""), 0, &id_list(&["1-1"])).await);
        assert_eq!(empty.code, "redis.stream_invalid_consumer", "{server}");
        cli(&state, conn, &format!("DEL {key}")).await;
        let no_key =
            fault(stream_claim(&state, conn, &key, &group, &bob, 0, &id_list(&["1-1"])).await);
        assert_eq!(no_key.code, "redis.stream_no_group", "{server}: {no_key:?}");

        close_connection(&state, conn).await.unwrap();
    }
}

/// 什么都没认领到时，目标消费者建不建出来随版本不同：7.x 起会建（一个空的消费者），
/// 5 / 6 不建。界面重读消费者列表，不替服务端假设。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn claiming_nothing_creates_the_consumer_only_on_newer_servers() {
    for server in SERVERS {
        let redis5 = server == "TEST_REDIS_5_PORT";
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("claim-nothing");
        seed(&state, conn, &key).await;
        let group = b64(b"g");

        let nothing = stream_claim(
            &state,
            conn,
            &key,
            &group,
            &b64(b"zed"),
            3_600_000,
            &id_list(&["1-1"]),
        )
        .await
        .unwrap();
        assert!(nothing.is_empty(), "{server}");
        let names = consumer_names(&state, conn, &key, &group).await;
        assert_eq!(
            names.contains(&"zed".to_string()),
            !redis5,
            "{server}: {names:?}"
        );

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/// 认领一条已被 XDEL 的条目：7.0 起不认领并顺手把它从 PEL 清掉；
/// Redis 5 照常认领（JUSTID 回出它的 ID），引用留在 PEL 里。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn claiming_a_deleted_entry_differs_by_version() {
    for server in SERVERS {
        let redis5 = server == "TEST_REDIS_5_PORT";
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("claim-deleted");
        seed(&state, conn, &key).await;
        let group = b64(b"g");
        cli(&state, conn, &format!("XDEL {key} 1-1")).await;

        let claimed = stream_claim(
            &state,
            conn,
            &key,
            &group,
            &b64(b"bob"),
            0,
            &id_list(&["1-1", "2-1"]),
        )
        .await
        .unwrap();
        let summary = get_stream_pending_summary(&state, conn, &key, &group)
            .await
            .unwrap();
        if redis5 {
            assert_eq!(claimed, ["1-1", "2-1"], "{server}");
            assert_eq!(summary.count, 5, "{server}");
            assert_eq!(
                owners(&pel(&state, conn, &key, &group).await)[0],
                ("1-1", "bob"),
                "{server}"
            );
        } else {
            assert_eq!(claimed, ["2-1"], "{server}");
            assert_eq!(summary.count, 4, "{server}");
            assert_eq!(summary.min_id.as_deref(), Some("2-1"), "{server}");
        }

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/// 过千条分块发：各块的结果拼起来是完整的，顺序与请求一致。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn acks_and_claims_add_up_across_chunks() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("chunks");
        let mut raw = direct(server).await;
        let mut pipe = redis::pipe();
        for ms in 1..=1_001 {
            pipe.cmd("XADD")
                .arg(&key)
                .arg(format!("{ms}-1"))
                .arg("f")
                .arg("v")
                .ignore();
        }
        pipe.cmd("XGROUP")
            .arg("CREATE")
            .arg(&key)
            .arg("g")
            .arg("0")
            .ignore();
        pipe.cmd("XREADGROUP")
            .arg("GROUP")
            .arg("g")
            .arg("alice")
            .arg("COUNT")
            .arg(2_000)
            .arg("STREAMS")
            .arg(&key)
            .arg(">")
            .ignore();
        let _: () = pipe.query_async(&mut raw).await.unwrap();
        let group = b64(b"g");
        let all: Vec<String> = (1..=1_001).map(|ms| format!("{ms}-1")).collect();

        let claimed = stream_claim(&state, conn, &key, &group, &b64(b"bob"), 0, &all)
            .await
            .unwrap();
        assert_eq!(claimed, all, "{server}");
        let acked = stream_ack(&state, conn, &key, &group, &all).await.unwrap();
        assert_eq!(acked, 1_001, "{server}");
        let summary = get_stream_pending_summary(&state, conn, &key, &group)
            .await
            .unwrap();
        assert_eq!(summary.count, 0, "{server}");

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn a_readonly_session_can_neither_ack_nor_claim() {
    let writer = AppState::default();
    let opened = open(&writer, "TEST_REDIS_PORT").await;
    let key = test_key("readonly-write");
    seed(&writer, &opened.connection_id, &key).await;

    let state = AppState::default();
    let mut readonly = config("TEST_REDIS_PORT");
    readonly.connection_read_only = Some(true);
    let session = open_connection(&state, readonly).await.unwrap();
    let conn = &session.connection_id;
    let group = b64(b"g");
    assert!(matches!(
        stream_ack(&state, conn, &key, &group, &id_list(&["1-1"])).await,
        Err(AppError::ReadonlyWriteRejected(_))
    ));
    assert!(matches!(
        stream_claim(
            &state,
            conn,
            &key,
            &group,
            &b64(b"bob"),
            0,
            &id_list(&["1-1"])
        )
        .await,
        Err(AppError::ReadonlyWriteRejected(_))
    ));
    let entries = pel(&state, conn, &key, &group).await;
    assert_eq!(entries.len(), 5);
    assert_eq!(text(&entries[0].consumer), "alice");
    close_connection(&state, conn).await.unwrap();

    cli(&writer, &opened.connection_id, &format!("DEL {key}")).await;
    close_connection(&writer, &opened.connection_id)
        .await
        .unwrap();
}

/// 目标消费者名与组名按字节发：非 UTF-8 的名字认领后原样出现在消费者列表与 PEL 里。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn claims_and_acks_take_non_utf8_names_as_bytes() {
    const GROUP: &[u8] = &[0xff, 0x00, b'g'];
    const CONSUMER: &[u8] = &[0x1f, 0x8b, 0x08];
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("claim-bytes");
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
            .arg("plain")
            .arg("STREAMS")
            .arg(&key)
            .arg(">")
            .query_async(&mut raw)
            .await
            .unwrap();
        let group = b64(GROUP);
        let consumer = b64(CONSUMER);

        let claimed = stream_claim(&state, conn, &key, &group, &consumer, 0, &id_list(&["1-1"]))
            .await
            .unwrap();
        assert_eq!(claimed, ["1-1"], "{server}");
        let consumers = get_stream_consumers(&state, conn, &key, &group)
            .await
            .unwrap();
        assert!(
            consumers
                .iter()
                .any(|candidate| candidate.name.base64.as_deref() == Some(consumer.as_str())),
            "{server}: {consumers:?}"
        );
        let entries = pel(&state, conn, &key, &group).await;
        assert_eq!(
            entries[0].consumer.base64.as_deref(),
            Some(consumer.as_str()),
            "{server}"
        );

        let acked = stream_ack(&state, conn, &key, &group, &id_list(&["1-1", "2-1"]))
            .await
            .unwrap();
        assert_eq!(acked, 2, "{server}");

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/* ── 组管理（XGROUP CREATE / DESTROY / SETID / DELCONSUMER） ── */

/// `consumer` 以 `>` 读一次（只读新投递给这个组的），回这次投递到它手里的 ID。
/// 不解析 XREADGROUP 的回复：没有 NOACK，投递了的就在 PEL 里，按持有者筛出来就是。
async fn deliver(
    state: &AppState,
    conn: &str,
    key: &str,
    group: &str,
    consumer: &str,
) -> Vec<String> {
    cli(
        state,
        conn,
        &format!("XREADGROUP GROUP {group} {consumer} STREAMS {key} >"),
    )
    .await;
    let mut mine = query("-", 1_000);
    mine.consumer_base64 = Some(b64(consumer.as_bytes()));
    get_stream_pending(state, conn, key, &b64(group.as_bytes()), &mine)
        .await
        .unwrap_or_else(|err| panic!("XPENDING failed: {err:?}"))
        .entries
        .into_iter()
        .map(|entry| entry.id)
        .collect()
}

async fn group_names(state: &AppState, conn: &str, key: &str) -> Vec<String> {
    get_stream_groups(state, conn, key)
        .await
        .unwrap_or_else(|err| panic!("XINFO GROUPS failed: {err:?}"))
        .iter()
        .map(|group| text(&group.name).to_string())
        .collect()
}

fn last_delivered(groups: &[StreamGroup], name: &str) -> String {
    groups
        .iter()
        .find(|group| text(&group.name) == name)
        .unwrap_or_else(|| panic!("group {name} should exist"))
        .last_delivered_id
        .clone()
}

/// 三种起点决定这个组之后收到什么：`$` 只收以后的新消息，`0` 收现有的全部，
/// 指定 ID 从它之后开始。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn a_new_group_receives_what_its_start_position_says() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("create");
        for ms in 1..=3 {
            cli(&state, conn, &format!("XADD {key} {ms}-1 f v")).await;
        }

        for (group, start) in [("tail", "$"), ("head", "0"), ("mid", "2-1")] {
            stream_create_group(&state, conn, &key, &b64(group.as_bytes()), start)
                .await
                .unwrap_or_else(|err| panic!("{server}: XGROUP CREATE {group} {start}: {err:?}"));
        }
        let groups = get_stream_groups(&state, conn, &key).await.unwrap();
        assert_eq!(last_delivered(&groups, "tail"), "3-1", "{server}");
        assert_eq!(last_delivered(&groups, "head"), "0-0", "{server}");
        assert_eq!(last_delivered(&groups, "mid"), "2-1", "{server}");

        assert!(
            deliver(&state, conn, &key, "tail", "c").await.is_empty(),
            "{server}"
        );
        assert_eq!(
            deliver(&state, conn, &key, "head", "c").await,
            ["1-1", "2-1", "3-1"],
            "{server}"
        );
        assert_eq!(
            deliver(&state, conn, &key, "mid", "c").await,
            ["3-1"],
            "{server}"
        );
        // 之后的新消息三个组都收得到
        cli(&state, conn, &format!("XADD {key} 4-1 f v")).await;
        assert_eq!(
            deliver(&state, conn, &key, "tail", "c").await,
            ["4-1"],
            "{server}"
        );

        // 重名
        let busy = fault(stream_create_group(&state, conn, &key, &b64(b"tail"), "0").await);
        assert_eq!(busy.code, "redis.stream_group_exists", "{server}: {busy:?}");
        // 格式类在拼命令时就拒绝，什么都不发
        let bad = fault(stream_create_group(&state, conn, &key, &b64(b"x"), "5").await);
        assert_eq!(bad.code, "redis.stream_invalid_id", "{server}: {bad:?}");
        // 空名字服务端会收，这里先拦
        let empty = fault(stream_create_group(&state, conn, &key, &b64(b""), "$").await);
        assert_eq!(
            empty.code, "redis.stream_invalid_group",
            "{server}: {empty:?}"
        );
        assert_eq!(group_names(&state, conn, &key).await.len(), 3, "{server}");

        // key 不存在：报错，而且不带 MKSTREAM —— 不会悄悄建出一个空 Stream
        cli(&state, conn, &format!("DEL {key}")).await;
        let missing = fault(stream_create_group(&state, conn, &key, &b64(b"g"), "$").await);
        assert_eq!(
            missing.code, "redis.stream_key_missing",
            "{server}: {missing:?}"
        );
        assert!(
            matches!(
                cli(&state, conn, &format!("EXISTS {key}")).await,
                RedisValue::Integer(0)
            ),
            "{server}"
        );

        close_connection(&state, conn).await.unwrap();
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn destroying_a_group_drops_it_with_its_pel() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("destroy");
        seed(&state, conn, &key).await;

        let destroyed = stream_destroy_group(&state, conn, &key, &b64(b"g"))
            .await
            .unwrap_or_else(|err| panic!("{server}: XGROUP DESTROY failed: {err:?}"));
        assert!(destroyed, "{server}");
        assert_eq!(group_names(&state, conn, &key).await, ["idle"], "{server}");
        // 组连同 PEL 一起没了
        let gone = fault(get_stream_pending_summary(&state, conn, &key, &b64(b"g")).await);
        assert_eq!(gone.code, "redis.stream_no_group", "{server}");
        // 已经不在：回 false，不报错
        let again = stream_destroy_group(&state, conn, &key, &b64(b"g"))
            .await
            .unwrap();
        assert!(!again, "{server}");

        cli(&state, conn, &format!("DEL {key}")).await;
        let missing = fault(stream_destroy_group(&state, conn, &key, &b64(b"idle")).await);
        assert_eq!(
            missing.code, "redis.stream_key_missing",
            "{server}: {missing:?}"
        );
        close_connection(&state, conn).await.unwrap();
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn moving_the_read_position_redelivers_or_skips_without_touching_the_pel() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("setid");
        seed(&state, conn, &key).await;
        let g = b64(b"g");
        // 不带 JUSTID 的认领计一次投递：3-1 的投递次数变成 2
        cli(&state, conn, &format!("XCLAIM {key} g alice 0 3-1")).await;
        let before = pel(&state, conn, &key, &g).await;
        assert_eq!(before[2].deliveries, 2, "{server}");

        // 往回：PEL 不动，之间的消息会再投递一次
        stream_set_group_id(&state, conn, &key, &g, "2-1")
            .await
            .unwrap_or_else(|err| panic!("{server}: XGROUP SETID failed: {err:?}"));
        let groups = get_stream_groups(&state, conn, &key).await.unwrap();
        assert_eq!(last_delivered(&groups, "g"), "2-1", "{server}");
        assert_eq!(
            owners(&pel(&state, conn, &key, &g).await),
            owners(&before),
            "{server}"
        );
        assert_eq!(
            deliver(&state, conn, &key, "g", "carol").await,
            ["3-1", "4-1", "5-1"],
            "{server}"
        );
        // 已在 PEL 里的被再投递时转到读它的消费者手里，投递次数**重置为 1**（不是加一，
        // Redis 5 / 7 / 8 一致）—— 按投递次数判断死信的消费者会把它当成第一次
        let after = pel(&state, conn, &key, &g).await;
        assert_eq!(after.len(), 5, "{server}");
        assert_eq!(
            owners(&after)[1..],
            [
                ("2-1", "alice"),
                ("3-1", "carol"),
                ("4-1", "carol"),
                ("5-1", "carol")
            ],
            "{server}"
        );
        assert_eq!(after[2].deliveries, 1, "{server}: {:?}", after[2]);

        // 往前：之间的消息这个组再也收不到
        let idle = b64(b"idle");
        stream_set_group_id(&state, conn, &key, &idle, "0")
            .await
            .unwrap();
        stream_set_group_id(&state, conn, &key, &idle, "3-1")
            .await
            .unwrap();
        assert_eq!(
            deliver(&state, conn, &key, "idle", "c").await,
            ["4-1", "5-1"],
            "{server}"
        );
        // `$`：跳到末尾
        stream_set_group_id(&state, conn, &key, &idle, "0")
            .await
            .unwrap();
        stream_set_group_id(&state, conn, &key, &idle, "$")
            .await
            .unwrap();
        cli(
            &state,
            conn,
            &format!("XREADGROUP GROUP idle d STREAMS {key} >"),
        )
        .await;
        assert_eq!(
            get_stream_pending_summary(&state, conn, &key, &idle)
                .await
                .unwrap()
                .consumers
                .iter()
                .find(|holder| text(&holder.name) == "d")
                .map(|holder| holder.count),
            None,
            "{server}: $ 之后没有可投递的"
        );

        let bad = fault(stream_set_group_id(&state, conn, &key, &g, "+").await);
        assert_eq!(bad.code, "redis.stream_invalid_id", "{server}");
        let nope = fault(stream_set_group_id(&state, conn, &key, &b64(b"nope"), "0").await);
        assert_eq!(nope.code, "redis.stream_no_group", "{server}: {nope:?}");
        cli(&state, conn, &format!("DEL {key}")).await;
        let missing = fault(stream_set_group_id(&state, conn, &key, &g, "0").await);
        assert_eq!(
            missing.code, "redis.stream_key_missing",
            "{server}: {missing:?}"
        );
        close_connection(&state, conn).await.unwrap();
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn deleting_a_consumer_erases_what_it_held_from_the_pel() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("delconsumer");
        seed(&state, conn, &key).await;
        let g = b64(b"g");

        let dropped = stream_delete_consumer(&state, conn, &key, &g, &b64(b"alice"))
            .await
            .unwrap_or_else(|err| panic!("{server}: XGROUP DELCONSUMER failed: {err:?}"));
        assert_eq!(dropped, 3, "{server}");
        // 不转给别人，直接从 PEL 抹掉
        assert_eq!(
            ids(&pel(&state, conn, &key, &g).await),
            ["4-1", "5-1"],
            "{server}"
        );
        assert_eq!(
            consumer_names(&state, conn, &key, &g).await,
            ["bob"],
            "{server}"
        );
        let groups = get_stream_groups(&state, conn, &key).await.unwrap();
        let group = groups
            .iter()
            .find(|group| text(&group.name) == "g")
            .unwrap();
        assert_eq!((group.consumers, group.pending), (1, 2), "{server}");

        // 不存在的消费者：回 0，不报错
        let none = stream_delete_consumer(&state, conn, &key, &g, &b64(b"alice"))
            .await
            .unwrap();
        assert_eq!(none, 0, "{server}");
        let nope =
            fault(stream_delete_consumer(&state, conn, &key, &b64(b"nope"), &b64(b"bob")).await);
        assert_eq!(nope.code, "redis.stream_no_group", "{server}: {nope:?}");
        cli(&state, conn, &format!("DEL {key}")).await;
        let missing = fault(stream_delete_consumer(&state, conn, &key, &g, &b64(b"bob")).await);
        assert_eq!(
            missing.code, "redis.stream_key_missing",
            "{server}: {missing:?}"
        );
        close_connection(&state, conn).await.unwrap();
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn a_readonly_session_cannot_manage_groups() {
    let writer = AppState::default();
    let opened = open(&writer, "TEST_REDIS_PORT").await;
    let key = test_key("readonly-groups");
    seed(&writer, &opened.connection_id, &key).await;

    let state = AppState::default();
    let mut readonly = config("TEST_REDIS_PORT");
    readonly.connection_read_only = Some(true);
    let session = open_connection(&state, readonly).await.unwrap();
    let conn = &session.connection_id;
    let g = b64(b"g");
    let rejected =
        |result: AppResult<()>| matches!(result, Err(AppError::ReadonlyWriteRejected(_)));
    assert!(rejected(
        stream_create_group(&state, conn, &key, &b64(b"new"), "$").await
    ));
    assert!(rejected(
        stream_set_group_id(&state, conn, &key, &g, "0").await
    ));
    assert!(matches!(
        stream_destroy_group(&state, conn, &key, &g).await,
        Err(AppError::ReadonlyWriteRejected(_))
    ));
    assert!(matches!(
        stream_delete_consumer(&state, conn, &key, &g, &b64(b"alice")).await,
        Err(AppError::ReadonlyWriteRejected(_))
    ));
    // 什么都没变
    let groups = get_stream_groups(&state, conn, &key).await.unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(last_delivered(&groups, "g"), "5-1");
    assert_eq!(pel(&state, conn, &key, &g).await.len(), 5);
    close_connection(&state, conn).await.unwrap();

    cli(&writer, &opened.connection_id, &format!("DEL {key}")).await;
    close_connection(&writer, &opened.connection_id)
        .await
        .unwrap();
}

/// 组名与消费者名按字节发：非 UTF-8 的名字能建、能设位置、能删消费者、能删组。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn group_management_takes_non_utf8_names_as_bytes() {
    const GROUP: &[u8] = &[0xff, 0x00, b'g'];
    const CONSUMER: &[u8] = &[0x1f, 0x8b, 0x08];
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("manage-bytes");
        cli(&state, conn, &format!("XADD {key} 1-1 f v")).await;
        cli(&state, conn, &format!("XADD {key} 2-1 f v")).await;
        let group = b64(GROUP);

        stream_create_group(&state, conn, &key, &group, "0")
            .await
            .unwrap_or_else(|err| panic!("{server}: create failed: {err:?}"));
        let groups = get_stream_groups(&state, conn, &key).await.unwrap();
        assert_eq!(groups.len(), 1, "{server}");
        assert_eq!(
            groups[0].name.base64.as_deref(),
            Some(group.as_str()),
            "{server}"
        );

        let mut raw = direct(server).await;
        let _: redis::Value = redis::cmd("XREADGROUP")
            .arg("GROUP")
            .arg(GROUP)
            .arg(CONSUMER)
            .arg("STREAMS")
            .arg(&key)
            .arg(">")
            .query_async(&mut raw)
            .await
            .unwrap();

        stream_set_group_id(&state, conn, &key, &group, "1-1")
            .await
            .unwrap();
        let groups = get_stream_groups(&state, conn, &key).await.unwrap();
        assert_eq!(groups[0].last_delivered_id, "1-1", "{server}");

        let dropped = stream_delete_consumer(&state, conn, &key, &group, &b64(CONSUMER))
            .await
            .unwrap();
        assert_eq!(dropped, 2, "{server}");
        assert!(get_stream_consumers(&state, conn, &key, &group)
            .await
            .unwrap()
            .is_empty());

        assert!(
            stream_destroy_group(&state, conn, &key, &group)
                .await
                .unwrap(),
            "{server}"
        );
        assert!(
            get_stream_groups(&state, conn, &key)
                .await
                .unwrap()
                .is_empty(),
            "{server}"
        );

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/* ── 恢复（XAUTOCLAIM … JUSTID、XNACK） ──────────────── */

/// XAUTOCLAIM 是 6.2 加的：Redis 7 与 Redis 8 各跑一次。
const AUTOCLAIM_SERVERS: [&str; 2] = ["TEST_REDIS_PORT", "TEST_REDIS_8_PORT"];

/// 把能力强行改成某个状态，模拟建连时判断错了（认不出的兼容实现得 unknown、照常发）。
async fn force_capability(state: &AppState, conn: &str, id: CapabilityId, to: CapabilityState) {
    let sessions = state.sessions.lock().await;
    sessions.get(conn).unwrap().runtime.set_capability(
        id,
        Capability {
            state: to,
            usable: true,
            reason: tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::RejectedAtRuntime,
        },
    );
}

async fn session_capability(state: &AppState, conn: &str, id: CapabilityId) -> Capability {
    let sessions = state.sessions.lock().await;
    sessions.get(conn).unwrap().runtime.capability(id)
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn autoclaim_stops_at_the_limit_and_resumes_from_next() {
    for server in AUTOCLAIM_SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("autoclaim");
        seed(&state, conn, &key).await;
        let group = b64(b"g");
        let carol = b64(b"carol");
        // 2-1 的条目没了，PEL 里留着悬空引用
        cli(&state, conn, &format!("XDEL {key} 2-1")).await;

        // 悬空引用也占 COUNT：第一轮 COUNT 2 认领 1-1、清掉 2-1，第二轮只剩 1 的余量
        let first = stream_autoclaim(&state, conn, &key, &group, &carol, 0, "0-0", 2)
            .await
            .unwrap_or_else(|err| panic!("{server}: XAUTOCLAIM failed: {err:?}"));
        assert_eq!(first.claimed, ["1-1", "3-1"], "{server}");
        assert_eq!(first.deleted, ["2-1"], "{server}");
        assert_eq!(first.next, "4-1", "{server}");
        // 悬空引用已经从 PEL 清掉
        assert_eq!(
            get_stream_pending_summary(&state, conn, &key, &group)
                .await
                .unwrap()
                .count,
            4,
            "{server}"
        );

        // 从 next 接着做：扫到末尾，游标回到 0-0
        let rest = stream_autoclaim(&state, conn, &key, &group, &carol, 0, &first.next, 100)
            .await
            .unwrap();
        assert_eq!(rest.claimed, ["4-1", "5-1"], "{server}");
        assert!(rest.deleted.is_empty(), "{server}");
        assert_eq!(rest.next, "0-0", "{server}");

        let entries = pel(&state, conn, &key, &group).await;
        assert_eq!(
            owners(&entries),
            [
                ("1-1", "carol"),
                ("3-1", "carol"),
                ("4-1", "carol"),
                ("5-1", "carol")
            ],
            "{server}"
        );
        // JUSTID：批量认领不算一次投递
        for entry in &entries {
            assert_eq!(entry.deliveries, 1, "{server}: {entry:?}");
        }
        assert!(
            consumer_names(&state, conn, &key, &group)
                .await
                .contains(&"carol".to_string()),
            "{server}"
        );

        // 闲置不足的不认领：刚认领过，闲置都清零了
        let fresh = stream_autoclaim(
            &state,
            conn,
            &key,
            &group,
            &b64(b"dave"),
            3_600_000,
            "0-0",
            100,
        )
        .await
        .unwrap();
        assert!(fresh.claimed.is_empty(), "{server}: {fresh:?}");
        assert_eq!(fresh.next, "0-0", "{server}");

        // 拼命令前就拒绝的；组与 key 不在了
        let empty =
            fault(stream_autoclaim(&state, conn, &key, &group, &b64(b""), 0, "0-0", 10).await);
        assert_eq!(empty.code, "redis.stream_invalid_consumer", "{server}");
        let bad_start =
            fault(stream_autoclaim(&state, conn, &key, &group, &carol, 0, "0", 10).await);
        assert_eq!(bad_start.code, "redis.stream_invalid_id", "{server}");
        let too_many =
            fault(stream_autoclaim(&state, conn, &key, &group, &carol, 0, "0-0", 10_001).await);
        assert_eq!(too_many.code, "redis.stream_invalid_count", "{server}");
        let nope =
            fault(stream_autoclaim(&state, conn, &key, &b64(b"nope"), &carol, 0, "0-0", 10).await);
        assert_eq!(nope.code, "redis.stream_no_group", "{server}: {nope:?}");
        cli(&state, conn, &format!("DEL {key}")).await;
        let gone = fault(stream_autoclaim(&state, conn, &key, &group, &carol, 0, "0-0", 10).await);
        assert_eq!(gone.code, "redis.stream_no_group", "{server}: {gone:?}");

        close_connection(&state, conn).await.unwrap();
    }
}

/// 过百条要发多轮：每轮 COUNT 100，最后一轮取剩余量，认领数恰好停在 limit。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn autoclaim_spans_rounds_and_takes_exactly_the_limit() {
    for server in AUTOCLAIM_SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("autoclaim-rounds");
        let mut raw = direct(server).await;
        let mut pipe = redis::pipe();
        for ms in 1..=250 {
            pipe.cmd("XADD")
                .arg(&key)
                .arg(format!("{ms}-1"))
                .arg("f")
                .arg("v")
                .ignore();
        }
        pipe.cmd("XGROUP")
            .arg("CREATE")
            .arg(&key)
            .arg("g")
            .arg("0")
            .ignore();
        pipe.cmd("XREADGROUP")
            .arg("GROUP")
            .arg("g")
            .arg("alice")
            .arg("COUNT")
            .arg(1_000)
            .arg("STREAMS")
            .arg(&key)
            .arg(">")
            .ignore();
        let _: () = pipe.query_async(&mut raw).await.unwrap();
        let group = b64(b"g");
        let bob = b64(b"bob");

        let first = stream_autoclaim(&state, conn, &key, &group, &bob, 0, "0-0", 130)
            .await
            .unwrap();
        let expected: Vec<String> = (1..=130).map(|ms| format!("{ms}-1")).collect();
        assert_eq!(first.claimed, expected, "{server}");
        assert_eq!(first.next, "131-1", "{server}");

        let rest = stream_autoclaim(&state, conn, &key, &group, &bob, 0, &first.next, 10_000)
            .await
            .unwrap();
        assert_eq!(rest.claimed.len(), 120, "{server}");
        assert_eq!(rest.claimed.first().map(String::as_str), Some("131-1"));
        assert_eq!(rest.next, "0-0", "{server}");
        let consumers = get_stream_consumers(&state, conn, &key, &group)
            .await
            .unwrap();
        let held: Vec<(&str, u64)> = consumers
            .iter()
            .map(|consumer| (text(&consumer.name), consumer.pending))
            .collect();
        assert_eq!(held, [("alice", 0), ("bob", 250)], "{server}");

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/// Redis 6.2 之前没有 XAUTOCLAIM：入口守卫在发命令之前拦下，原因原样是能力的 reason；
/// 判断错了（强行判成可用）时服务端报 unknown command，本次按能力不足报告并在会话内降级。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn autoclaim_is_refused_on_redis_5_and_a_wrong_guess_degrades() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_5_PORT").await;
    let conn = &opened.connection_id;
    let capability = opened.capabilities[&CapabilityId::Xautoclaim].clone();
    assert_eq!(capability.state, CapabilityState::Unsupported);
    assert!(!capability.usable);
    let key = test_key("autoclaim-5");
    seed(&state, conn, &key).await;
    let group = b64(b"g");

    let refused =
        fault(stream_autoclaim(&state, conn, &key, &group, &b64(b"bob"), 0, "0-0", 10).await);
    assert_eq!(refused.code, "redis.capability_unsupported");
    assert_eq!(
        refused.args,
        refused_args(CapabilityId::Xautoclaim, &capability.reason)
    );

    force_capability(
        &state,
        conn,
        CapabilityId::Xautoclaim,
        CapabilityState::Unknown,
    )
    .await;
    let rejected =
        fault(stream_autoclaim(&state, conn, &key, &group, &b64(b"bob"), 0, "0-0", 10).await);
    assert_eq!(
        rejected.code, "redis.capability_unsupported",
        "{rejected:?}"
    );
    let degraded = session_capability(&state, conn, CapabilityId::Xautoclaim).await;
    assert_eq!(degraded.state, CapabilityState::Unsupported);
    assert!(!degraded.usable);
    // 什么都没认领
    assert_eq!(
        text(&pel(&state, conn, &key, &group).await[0].consumer),
        "alice"
    );

    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

/// LLONG_MAX：`XNACK FATAL` 把投递次数置成它，作为永久失败的标记。
const FATAL_DELIVERIES: u64 = i64::MAX as u64;

/// XNACK 是 Redis 8.8 加的，只在 Redis 8 上跑。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn nack_releases_holders_and_sets_deliveries_by_mode() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_8_PORT").await;
    let conn = &opened.connection_id;
    assert_eq!(
        opened.capabilities[&CapabilityId::Xnack].state,
        CapabilityState::Supported
    );
    let key = test_key("nack");
    seed(&state, conn, &key).await;
    let group = b64(b"g");
    // 让闲置明显大于 0，才看得出释放把它清成了「随时可认领」
    tokio::time::sleep(Duration::from_millis(200)).await;

    let silent = stream_nack(
        &state,
        conn,
        &key,
        &group,
        &id_list(&["1-1"]),
        StreamNackMode::Silent,
    )
    .await
    .unwrap_or_else(|err| panic!("XNACK failed: {err:?}"));
    assert_eq!(silent, 1);
    // 9-9 不在 PEL 里，不计
    let fail = stream_nack(
        &state,
        conn,
        &key,
        &group,
        &id_list(&["2-1", "9-9"]),
        StreamNackMode::Fail,
    )
    .await
    .unwrap();
    assert_eq!(fail, 1);
    let fatal = stream_nack(
        &state,
        conn,
        &key,
        &group,
        &id_list(&["4-1"]),
        StreamNackMode::Fatal,
    )
    .await
    .unwrap();
    assert_eq!(fatal, 1);

    let entries = pel(&state, conn, &key, &group).await;
    let seen: Vec<(&str, &str, i64, u64)> = entries
        .iter()
        .map(|entry| {
            let idle = if entry.idle_ms < 0 { -1 } else { 0 };
            (
                entry.id.as_str(),
                text(&entry.consumer),
                idle,
                entry.deliveries,
            )
        })
        .collect();
    // 释放的：持有者为空、闲置回 -1（最后投递时间置 0）；投递次数 SILENT 减一、FAIL 不变、FATAL 是 LLONG_MAX
    assert_eq!(
        seen,
        [
            ("1-1", "", -1, 0),
            ("2-1", "", -1, 1),
            ("3-1", "alice", 0, 1),
            ("4-1", "", -1, FATAL_DELIVERIES),
            ("5-1", "bob", 0, 1),
        ]
    );
    assert!(entries[2].idle_ms >= 100, "{:?}", entries[2]);
    // 不从 PEL 移除；没有持有者的不算在任何消费者头上
    let summary = get_stream_pending_summary(&state, conn, &key, &group)
        .await
        .unwrap();
    assert_eq!(summary.count, 5);
    let holders: Vec<(&str, u64)> = summary
        .consumers
        .iter()
        .map(|consumer| (text(&consumer.name), consumer.count))
        .collect();
    assert_eq!(holders, [("alice", 1), ("bob", 1)]);

    // 已经没有持有者的再释放一次照样计；SILENT 不会把投递次数减到 0 以下
    let again = stream_nack(
        &state,
        conn,
        &key,
        &group,
        &id_list(&["1-1"]),
        StreamNackMode::Silent,
    )
    .await
    .unwrap();
    assert_eq!(again, 1);
    assert_eq!(pel(&state, conn, &key, &group).await[0].deliveries, 0);

    // 释放的随时可认领：最小闲置一小时照样拿得到，没释放的拿不到
    let claimed = stream_claim(
        &state,
        conn,
        &key,
        &group,
        &b64(b"dave"),
        3_600_000,
        &id_list(&["1-1", "3-1"]),
    )
    .await
    .unwrap();
    assert_eq!(claimed, ["1-1"]);
    let swept = stream_autoclaim(
        &state,
        conn,
        &key,
        &group,
        &b64(b"dave"),
        3_600_000,
        "0-0",
        100,
    )
    .await
    .unwrap();
    assert_eq!(swept.claimed, ["2-1", "4-1"]);

    assert_eq!(
        stream_nack(&state, conn, &key, &group, &[], StreamNackMode::Fail)
            .await
            .unwrap(),
        0
    );
    let nope = fault(
        stream_nack(
            &state,
            conn,
            &key,
            &b64(b"nope"),
            &id_list(&["3-1"]),
            StreamNackMode::Fail,
        )
        .await,
    );
    assert_eq!(nope.code, "redis.stream_no_group", "{nope:?}");
    cli(&state, conn, &format!("DEL {key}")).await;
    let gone = fault(
        stream_nack(
            &state,
            conn,
            &key,
            &group,
            &id_list(&["3-1"]),
            StreamNackMode::Fail,
        )
        .await,
    );
    assert_eq!(gone.code, "redis.stream_no_group", "{gone:?}");
    close_connection(&state, conn).await.unwrap();
}

/// 同一个 ID 写几次，服务端就释放几次（SILENT 每次减一）、认领回复里就列几次；后端去重，只算一次。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn duplicate_ids_are_released_and_claimed_once() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_8_PORT").await;
    let conn = &opened.connection_id;
    let key = test_key("dup-ids");
    seed(&state, conn, &key).await;
    let group = b64(b"g");
    // 1-1 再投递一次：投递次数 2，SILENT 释放一次应当回到 1
    cli(&state, conn, &format!("XCLAIM {key} g alice 0 1-1")).await;

    let released = stream_nack(
        &state,
        conn,
        &key,
        &group,
        &id_list(&["1-1", "1-1", "1-1"]),
        StreamNackMode::Silent,
    )
    .await
    .unwrap();
    assert_eq!(released, 1);
    let entry = pel(&state, conn, &key, &group)
        .await
        .into_iter()
        .find(|entry| entry.id == "1-1")
        .unwrap();
    assert_eq!(entry.deliveries, 1, "{entry:?}");

    let claimed = stream_claim(
        &state,
        conn,
        &key,
        &group,
        &b64(b"carol"),
        0,
        &id_list(&["2-1", "2-1", "3-1"]),
    )
    .await
    .unwrap();
    assert_eq!(claimed, id_list(&["2-1", "3-1"]));

    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

/// Redis 7 没有 XNACK：入口守卫拦下；强行判成可用时服务端报 unknown command，降级。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn nack_is_refused_without_xnack_and_a_wrong_guess_degrades() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let conn = &opened.connection_id;
    let capability = opened.capabilities[&CapabilityId::Xnack].clone();
    assert_eq!(capability.state, CapabilityState::Unsupported);
    let key = test_key("nack-7");
    seed(&state, conn, &key).await;
    let group = b64(b"g");

    let refused = fault(
        stream_nack(
            &state,
            conn,
            &key,
            &group,
            &id_list(&["1-1"]),
            StreamNackMode::Silent,
        )
        .await,
    );
    assert_eq!(refused.code, "redis.capability_unsupported");
    assert_eq!(
        refused.args,
        refused_args(CapabilityId::Xnack, &capability.reason)
    );

    force_capability(&state, conn, CapabilityId::Xnack, CapabilityState::Unknown).await;
    let rejected = fault(
        stream_nack(
            &state,
            conn,
            &key,
            &group,
            &id_list(&["1-1"]),
            StreamNackMode::Silent,
        )
        .await,
    );
    assert_eq!(
        rejected.code, "redis.capability_unsupported",
        "{rejected:?}"
    );
    let degraded = session_capability(&state, conn, CapabilityId::Xnack).await;
    assert_eq!(degraded.state, CapabilityState::Unsupported);
    assert_eq!(
        text(&pel(&state, conn, &key, &group).await[0].consumer),
        "alice"
    );

    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn a_readonly_session_can_neither_autoclaim_nor_nack() {
    let writer = AppState::default();
    let opened = open(&writer, "TEST_REDIS_8_PORT").await;
    let key = test_key("readonly-recover");
    seed(&writer, &opened.connection_id, &key).await;

    let state = AppState::default();
    let mut readonly = config("TEST_REDIS_8_PORT");
    readonly.connection_read_only = Some(true);
    let session = open_connection(&state, readonly).await.unwrap();
    let conn = &session.connection_id;
    let group = b64(b"g");
    assert!(matches!(
        stream_autoclaim(&state, conn, &key, &group, &b64(b"bob"), 0, "0-0", 10).await,
        Err(AppError::ReadonlyWriteRejected(_))
    ));
    assert!(matches!(
        stream_nack(
            &state,
            conn,
            &key,
            &group,
            &id_list(&["1-1"]),
            StreamNackMode::Fatal
        )
        .await,
        Err(AppError::ReadonlyWriteRejected(_))
    ));
    let entries = pel(&state, conn, &key, &group).await;
    assert_eq!(owners(&entries)[0], ("1-1", "alice"));
    assert_eq!(entries[0].deliveries, 1);
    close_connection(&state, conn).await.unwrap();

    cli(&writer, &opened.connection_id, &format!("DEL {key}")).await;
    close_connection(&writer, &opened.connection_id)
        .await
        .unwrap();
}

/* ── 带引用策略的删除（XACKDEL、XDELEX、XTRIM 策略，8.2） ── */

use StreamDeleteOutcome::{Deleted, Missing, Referenced};

/// 六条消息 1-1 … 6-1；组 `g1` 里 alice 读了前四条、组 `g2` 里 bob 读了前两条，都没确认。
/// 所以 1-1、2-1 两个组都有引用，3-1、4-1 只在 g1 的 PEL 里、g2 还没读到，5-1、6-1 谁都没读到。
async fn seed_two_groups(state: &AppState, conn: &str, key: &str) {
    for ms in 1..=6 {
        cli(state, conn, &format!("XADD {key} {ms}-1 f v{ms}")).await;
    }
    cli(state, conn, &format!("XGROUP CREATE {key} g1 0")).await;
    cli(state, conn, &format!("XGROUP CREATE {key} g2 0")).await;
    cli(
        state,
        conn,
        &format!("XREADGROUP GROUP g1 alice COUNT 4 STREAMS {key} >"),
    )
    .await;
    cli(
        state,
        conn,
        &format!("XREADGROUP GROUP g2 bob COUNT 2 STREAMS {key} >"),
    )
    .await;
}

async fn pel_ids(state: &AppState, conn: &str, key: &str, group: &str) -> Vec<String> {
    pel(state, conn, key, &b64(group.as_bytes()))
        .await
        .iter()
        .map(|entry| entry.id.clone())
        .collect()
}

async fn xlen(state: &AppState, conn: &str, key: &str) -> i64 {
    match cli(state, conn, &format!("XLEN {key}")).await {
        RedisValue::Integer(len) => len,
        other => panic!("XLEN returned {other:?}"),
    }
}

/// XACKDEL / XDELEX 是 Redis 8.2 与 Valkey 9.2 加的：两家各跑一次。
/// XTRIM 的策略参数 Valkey 还不认，那条用例只在 Redis 8 上跑。
const REF_POLICY_SERVERS: [&str; 2] = ["TEST_REDIS_8_PORT", "TEST_VALKEY_9_PORT"];

/// XACKDEL：先在这个组里确认，再按策略决定删不删条目、动不动别的组的 PEL。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn ack_delete_policies_decide_what_happens_to_other_groups() {
    for server in REF_POLICY_SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        assert!(
            opened.capabilities[&CapabilityId::Xackdel].usable,
            "{server}"
        );
        let g1 = b64(b"g1");

        // keepRef：删掉条目，g2 的引用留着悬空。-1 是「这个组的 PEL 里没有它」：
        // 5-1 在流里、只是 g1 没读到，同样是 -1，既没确认也没删
        let key = test_key("ackdel-keep");
        seed_two_groups(&state, conn, &key).await;
        let keep = stream_ack_delete(
            &state,
            conn,
            &key,
            &g1,
            &id_list(&["1-1", "5-1", "9-9"]),
            StreamRefPolicy::KeepRef,
        )
        .await
        .unwrap_or_else(|err| panic!("{server}: XACKDEL failed: {err:?}"));
        assert_eq!(keep, [Deleted, Missing, Missing], "{server}");
        assert_eq!(xlen(&state, conn, &key).await, 5, "{server}");
        assert_eq!(
            pel_ids(&state, conn, &key, "g1").await,
            ["2-1", "3-1", "4-1"],
            "{server}"
        );
        assert_eq!(
            pel_ids(&state, conn, &key, "g2").await,
            ["1-1", "2-1"],
            "{server}"
        );
        // 悬空引用照样能确认并「删除」：回 1，引用离开 g2 的 PEL
        let dangling = stream_ack_delete(
            &state,
            conn,
            &key,
            &b64(b"g2"),
            &id_list(&["1-1"]),
            StreamRefPolicy::KeepRef,
        )
        .await
        .unwrap();
        assert_eq!(dangling, [Deleted], "{server}");
        assert_eq!(pel_ids(&state, conn, &key, "g2").await, ["2-1"], "{server}");
        cli(&state, conn, &format!("DEL {key}")).await;

        // delRef：连 g2 的引用一起移除
        let key = test_key("ackdel-del");
        seed_two_groups(&state, conn, &key).await;
        let del = stream_ack_delete(
            &state,
            conn,
            &key,
            &g1,
            &id_list(&["1-1"]),
            StreamRefPolicy::DelRef,
        )
        .await
        .unwrap();
        assert_eq!(del, [Deleted], "{server}");
        assert_eq!(pel_ids(&state, conn, &key, "g2").await, ["2-1"], "{server}");
        assert_eq!(xlen(&state, conn, &key).await, 5, "{server}");
        cli(&state, conn, &format!("DEL {key}")).await;

        // acked：g2 还有引用（1-1 在它的 PEL 里）或还没读到（3-1）的回 2——g1 里已经确认掉了，条目留着
        let key = test_key("ackdel-acked");
        seed_two_groups(&state, conn, &key).await;
        let acked = stream_ack_delete(
            &state,
            conn,
            &key,
            &g1,
            &id_list(&["1-1", "3-1"]),
            StreamRefPolicy::Acked,
        )
        .await
        .unwrap();
        assert_eq!(acked, [Referenced, Referenced], "{server}");
        assert_eq!(
            pel_ids(&state, conn, &key, "g1").await,
            ["2-1", "4-1"],
            "{server}"
        );
        assert_eq!(
            pel_ids(&state, conn, &key, "g2").await,
            ["1-1", "2-1"],
            "{server}"
        );
        assert_eq!(xlen(&state, conn, &key).await, 6, "{server}");
        // g2 也确认过的才删
        assert_eq!(
            stream_ack(&state, conn, &key, &b64(b"g2"), &id_list(&["2-1"]))
                .await
                .unwrap(),
            1,
            "{server}"
        );
        let last = stream_ack_delete(
            &state,
            conn,
            &key,
            &g1,
            &id_list(&["2-1"]),
            StreamRefPolicy::Acked,
        )
        .await
        .unwrap();
        assert_eq!(last, [Deleted], "{server}");
        assert_eq!(xlen(&state, conn, &key).await, 5, "{server}");

        // 组不存在不报错（不同于 XNACK 的 NOGROUP），逐个回 -1、什么都没动；key 不存在同样全是 -1
        let nope = stream_ack_delete(
            &state,
            conn,
            &key,
            &b64(b"nope"),
            &id_list(&["4-1"]),
            StreamRefPolicy::DelRef,
        )
        .await
        .unwrap_or_else(|err| panic!("{server}: XACKDEL on a missing group: {err:?}"));
        assert_eq!(nope, [Missing], "{server}");
        assert_eq!(xlen(&state, conn, &key).await, 5, "{server}");
        cli(&state, conn, &format!("DEL {key}")).await;
        let gone = stream_ack_delete(
            &state,
            conn,
            &key,
            &g1,
            &id_list(&["1-1", "2-1"]),
            StreamRefPolicy::KeepRef,
        )
        .await
        .unwrap();
        assert_eq!(gone, [Missing, Missing], "{server}");
        assert!(
            stream_ack_delete(&state, conn, &key, &g1, &[], StreamRefPolicy::KeepRef)
                .await
                .unwrap()
                .is_empty(),
            "{server}"
        );
        close_connection(&state, conn).await.unwrap();
    }
}

/// XDELEX：不经过某个组，按策略删条目；过千条分块，结局按请求的顺序拼起来。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn delete_ex_policies_and_a_stream_without_groups() {
    for server in REF_POLICY_SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        assert!(
            opened.capabilities[&CapabilityId::StreamRefPolicy].usable,
            "{server}"
        );

        let key = test_key("delex");
        seed_two_groups(&state, conn, &key).await;
        // keepRef 同 XDEL：引用留在两个组的 PEL 里
        let keep = stream_delete_ex(
            &state,
            conn,
            &key,
            &id_list(&["1-1", "9-9"]),
            StreamRefPolicy::KeepRef,
        )
        .await
        .unwrap_or_else(|err| panic!("{server}: XDELEX failed: {err:?}"));
        assert_eq!(keep, [Deleted, Missing], "{server}");
        assert_eq!(
            pel_ids(&state, conn, &key, "g1").await,
            ["1-1", "2-1", "3-1", "4-1"],
            "{server}"
        );
        // delRef：两个组的引用都移除
        let del = stream_delete_ex(
            &state,
            conn,
            &key,
            &id_list(&["2-1"]),
            StreamRefPolicy::DelRef,
        )
        .await
        .unwrap();
        assert_eq!(del, [Deleted], "{server}");
        assert_eq!(
            pel_ids(&state, conn, &key, "g1").await,
            ["1-1", "3-1", "4-1"],
            "{server}"
        );
        assert_eq!(pel_ids(&state, conn, &key, "g2").await, ["1-1"], "{server}");
        // acked：在 PEL 里的（3-1）与还没投递给某个组的（5-1）都算有引用
        let acked = stream_delete_ex(
            &state,
            conn,
            &key,
            &id_list(&["3-1", "5-1"]),
            StreamRefPolicy::Acked,
        )
        .await
        .unwrap();
        assert_eq!(acked, [Referenced, Referenced], "{server}");
        assert_eq!(xlen(&state, conn, &key).await, 4, "{server}");
        // acked 下不在流里的 ID，两家不同。小于两个组 last-delivered-id（g1 4-1、g2 2-1）的 1-5 都回 -1；
        // 大于 g1 last-delivered-id 的 5-5，Redis 先判「还有引用」回 2（哪怕条目根本不在），Valkey 回 -1
        let absent = stream_delete_ex(
            &state,
            conn,
            &key,
            &id_list(&["1-5", "5-5"]),
            StreamRefPolicy::Acked,
        )
        .await
        .unwrap();
        let expected = if opened.server.flavor == ServerFlavor::Valkey {
            [Missing, Missing]
        } else {
            [Missing, Referenced]
        };
        assert_eq!(absent, expected, "{server}");
        assert_eq!(xlen(&state, conn, &key).await, 4, "{server}");
        cli(&state, conn, &format!("DEL {key}")).await;

        // 没有消费组时 acked 照删（回 1）：文档说可能回 2，Redis 8.12 与 Valkey 9.2.2 实测都不是
        let lonely = test_key("delex-lonely");
        cli(&state, conn, &format!("XADD {lonely} 1-1 f v")).await;
        let alone = stream_delete_ex(
            &state,
            conn,
            &lonely,
            &id_list(&["1-1"]),
            StreamRefPolicy::Acked,
        )
        .await
        .unwrap();
        assert_eq!(alone, [Deleted], "{server}");
        // 删到 0 条 key 仍在；key 不存在时全是 -1
        assert_eq!(xlen(&state, conn, &lonely).await, 0, "{server}");
        cli(&state, conn, &format!("DEL {lonely}")).await;
        let gone = stream_delete_ex(
            &state,
            conn,
            &lonely,
            &id_list(&["1-1", "2-1"]),
            StreamRefPolicy::DelRef,
        )
        .await
        .unwrap();
        assert_eq!(gone, [Missing, Missing], "{server}");

        // 过千条分块：每块的 IDS numids 按本块写，结局按请求的顺序
        let big = test_key("delex-chunks");
        let mut raw = direct(server).await;
        let mut pipe = redis::pipe();
        for ms in 1..=1_000 {
            pipe.cmd("XADD")
                .arg(&big)
                .arg(format!("{ms}-1"))
                .arg("f")
                .arg("v")
                .ignore();
        }
        let _: () = pipe.query_async(&mut raw).await.unwrap();
        // 第 1001 个不存在
        let all: Vec<String> = (1..=1_001).map(|ms| format!("{ms}-1")).collect();
        let outcomes = stream_delete_ex(&state, conn, &big, &all, StreamRefPolicy::KeepRef)
            .await
            .unwrap();
        assert_eq!(outcomes.len(), 1_001, "{server}");
        assert!(
            outcomes[..1_000].iter().all(|outcome| *outcome == Deleted),
            "{server}"
        );
        assert_eq!(outcomes[1_000], Missing, "{server}");
        cli(&state, conn, &format!("DEL {big}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/// XTRIM 带策略：删除数只算真正删掉的，`acked` 跳过还有引用的条目、不在第一条处停住。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn trim_with_a_policy_counts_only_what_it_deleted() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_8_PORT").await;
    let conn = &opened.connection_id;
    assert!(opened.capabilities[&CapabilityId::XtrimRefPolicy].usable);
    let trim = |key: String, strategy, threshold: &'static str, policy| {
        let state = &state;
        async move {
            stream_trim(state, conn, &key, strategy, threshold, false, Some(policy))
                .await
                .unwrap_or_else(|err| panic!("XTRIM {threshold} {policy:?} failed: {err:?}"))
        }
    };

    // acked：要删的四条都还有引用（在 PEL 里，或 g2 还没读到），一条都不删
    let key = test_key("trim-acked");
    seed_two_groups(&state, conn, &key).await;
    assert_eq!(
        trim(
            key.clone(),
            StreamTrimStrategy::MaxLen,
            "2",
            StreamRefPolicy::Acked
        )
        .await,
        0
    );
    assert_eq!(xlen(&state, conn, &key).await, 6);
    // 两个组都只确认了 2-1：MINID 4-1 跳过还有引用的 1-1、3-1，只删 2-1 —— 不在 1-1 处停住
    for group in ["g1", "g2"] {
        stream_ack(
            &state,
            conn,
            &key,
            &b64(group.as_bytes()),
            &id_list(&["2-1"]),
        )
        .await
        .unwrap();
    }
    assert_eq!(
        trim(
            key.clone(),
            StreamTrimStrategy::MinId,
            "4-1",
            StreamRefPolicy::Acked
        )
        .await,
        1
    );
    assert_eq!(xlen(&state, conn, &key).await, 5);
    assert_eq!(
        pel_ids(&state, conn, &key, "g1").await,
        ["1-1", "3-1", "4-1"]
    );
    cli(&state, conn, &format!("DEL {key}")).await;

    // delRef：删掉四条，两个组 PEL 里对它们的引用一并移除
    let key = test_key("trim-delref");
    seed_two_groups(&state, conn, &key).await;
    assert_eq!(
        trim(
            key.clone(),
            StreamTrimStrategy::MaxLen,
            "2",
            StreamRefPolicy::DelRef
        )
        .await,
        4
    );
    assert!(pel_ids(&state, conn, &key, "g1").await.is_empty());
    assert!(pel_ids(&state, conn, &key, "g2").await.is_empty());
    cli(&state, conn, &format!("DEL {key}")).await;

    // keepRef 同不带策略：引用留着悬空
    let key = test_key("trim-keepref");
    seed_two_groups(&state, conn, &key).await;
    assert_eq!(
        trim(
            key.clone(),
            StreamTrimStrategy::MaxLen,
            "2",
            StreamRefPolicy::KeepRef
        )
        .await,
        4
    );
    assert_eq!(
        pel_ids(&state, conn, &key, "g1").await,
        ["1-1", "2-1", "3-1", "4-1"]
    );
    // 近似模式也收策略
    assert!(stream_trim(
        &state,
        conn,
        &key,
        StreamTrimStrategy::MaxLen,
        "0",
        true,
        Some(StreamRefPolicy::DelRef)
    )
    .await
    .is_ok());
    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

/// Redis 7 没有 XACKDEL / XDELEX，XTRIM 也不认策略：入口守卫拦下，不带策略的裁剪照常；
/// 强行判成可用时 XACKDEL / XDELEX 报 unknown command、XTRIM 报 syntax error，都按能力不足报告并降级。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn ref_policies_are_refused_on_redis_7_and_a_wrong_guess_degrades() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let conn = &opened.connection_id;
    let ackdel = opened.capabilities[&CapabilityId::Xackdel].clone();
    let policy = opened.capabilities[&CapabilityId::StreamRefPolicy].clone();
    let trim_policy = opened.capabilities[&CapabilityId::XtrimRefPolicy].clone();
    assert_eq!(ackdel.state, CapabilityState::Unsupported);
    assert_eq!(policy.state, CapabilityState::Unsupported);
    assert_eq!(trim_policy.state, CapabilityState::Unsupported);
    let key = test_key("ref-7");
    seed_two_groups(&state, conn, &key).await;
    let g1 = b64(b"g1");
    let one = id_list(&["1-1"]);

    let refused =
        fault(stream_ack_delete(&state, conn, &key, &g1, &one, StreamRefPolicy::KeepRef).await);
    assert_eq!(refused.code, "redis.capability_unsupported");
    assert_eq!(
        refused.args,
        refused_args(CapabilityId::Xackdel, &ackdel.reason)
    );
    let refused = fault(stream_delete_ex(&state, conn, &key, &one, StreamRefPolicy::KeepRef).await);
    assert_eq!(
        refused.args,
        refused_args(CapabilityId::StreamRefPolicy, &policy.reason)
    );
    let refused = fault(
        stream_trim(
            &state,
            conn,
            &key,
            StreamTrimStrategy::MaxLen,
            "2",
            false,
            Some(StreamRefPolicy::Acked),
        )
        .await,
    );
    assert_eq!(refused.code, "redis.capability_unsupported");
    assert_eq!(
        refused.args,
        refused_args(CapabilityId::XtrimRefPolicy, &trim_policy.reason)
    );
    assert_eq!(xlen(&state, conn, &key).await, 6);

    force_capability(
        &state,
        conn,
        CapabilityId::Xackdel,
        CapabilityState::Unknown,
    )
    .await;
    let rejected =
        fault(stream_ack_delete(&state, conn, &key, &g1, &one, StreamRefPolicy::KeepRef).await);
    assert_eq!(
        rejected.code, "redis.capability_unsupported",
        "{rejected:?}"
    );
    assert!(
        !session_capability(&state, conn, CapabilityId::Xackdel)
            .await
            .usable
    );
    // 没确认：g1 的 PEL 原样
    assert_eq!(pel_ids(&state, conn, &key, "g1").await.len(), 4);

    force_capability(
        &state,
        conn,
        CapabilityId::StreamRefPolicy,
        CapabilityState::Unknown,
    )
    .await;
    let rejected =
        fault(stream_delete_ex(&state, conn, &key, &one, StreamRefPolicy::KeepRef).await);
    assert_eq!(
        rejected.code, "redis.capability_unsupported",
        "{rejected:?}"
    );
    assert_eq!(
        session_capability(&state, conn, CapabilityId::StreamRefPolicy)
            .await
            .state,
        CapabilityState::Unsupported
    );
    // XTRIM 里策略是参数：服务端回 syntax error，同样认作能力判错
    force_capability(
        &state,
        conn,
        CapabilityId::XtrimRefPolicy,
        CapabilityState::Unknown,
    )
    .await;
    let rejected = fault(
        stream_trim(
            &state,
            conn,
            &key,
            StreamTrimStrategy::MaxLen,
            "2",
            false,
            Some(StreamRefPolicy::KeepRef),
        )
        .await,
    );
    assert_eq!(
        rejected.code, "redis.capability_unsupported",
        "{rejected:?}"
    );
    assert!(
        !session_capability(&state, conn, CapabilityId::XtrimRefPolicy)
            .await
            .usable
    );
    assert_eq!(xlen(&state, conn, &key).await, 6);
    // 不带策略的裁剪不受影响
    assert_eq!(
        stream_trim(
            &state,
            conn,
            &key,
            StreamTrimStrategy::MaxLen,
            "5",
            false,
            None
        )
        .await
        .unwrap(),
        1
    );

    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn a_readonly_session_can_neither_ack_delete_nor_delete_by_policy() {
    let writer = AppState::default();
    let opened = open(&writer, "TEST_REDIS_8_PORT").await;
    let key = test_key("readonly-ref");
    seed_two_groups(&writer, &opened.connection_id, &key).await;

    let state = AppState::default();
    let mut readonly = config("TEST_REDIS_8_PORT");
    readonly.connection_read_only = Some(true);
    let session = open_connection(&state, readonly).await.unwrap();
    let conn = &session.connection_id;
    let one = id_list(&["1-1"]);
    assert!(matches!(
        stream_ack_delete(
            &state,
            conn,
            &key,
            &b64(b"g1"),
            &one,
            StreamRefPolicy::DelRef
        )
        .await,
        Err(AppError::ReadonlyWriteRejected(_))
    ));
    assert!(matches!(
        stream_delete_ex(&state, conn, &key, &one, StreamRefPolicy::DelRef).await,
        Err(AppError::ReadonlyWriteRejected(_))
    ));
    assert!(matches!(
        stream_trim(
            &state,
            conn,
            &key,
            StreamTrimStrategy::MaxLen,
            "0",
            false,
            Some(StreamRefPolicy::DelRef)
        )
        .await,
        Err(AppError::ReadonlyWriteRejected(_))
    ));
    assert_eq!(xlen(&state, conn, &key).await, 6);
    assert_eq!(pel_ids(&state, conn, &key, "g1").await.len(), 4);
    close_connection(&state, conn).await.unwrap();

    cli(&writer, &opened.connection_id, &format!("DEL {key}")).await;
    close_connection(&writer, &opened.connection_id)
        .await
        .unwrap();
}

//! Stream 写路径（XADD / XDEL / XTRIM）与字段级重取的端到端测试。默认忽略，由 scripts/dev/e2e.ps1 运行。
//!
//! 纯函数部分（ID 校验、分块、错误翻译、回复解析）在 `services/values/stream_write.rs` 有单元测试；
//! 这里验的是只有真实服务端才说得清的事：`last-generated-id` 把已删条目也算进去、
//! XDEL 对不存在的 ID 怎么计数、Redis 5 不认 `MINID`、删到 0 条 key 还在。
//! 凡是两个版本都该成立的，Redis 7（`TEST_REDIS_PORT`）与 Redis 5（`TEST_REDIS_5_PORT`）各跑一次。

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serial_test::serial;
use tsubasa_redis_manager_lib::error::{AppErrorPayload, AppResult};
use tsubasa_redis_manager_lib::models::{ConnectionConfig, ConnectionOpened, RedisValue};
use tsubasa_redis_manager_lib::services::capabilities::{
    Capability, CapabilityId, CapabilityState,
};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::values::{
    get_full_value, stream_add, stream_delete, stream_trim, StreamFieldInput, StreamTrimStrategy,
    ValueRef,
};
use tsubasa_redis_manager_lib::state::AppState;

const SERVERS: [&str; 2] = ["TEST_REDIS_PORT", "TEST_REDIS_5_PORT"];

fn config(port_var: &str) -> ConnectionConfig {
    let port = std::env::var(port_var)
        .unwrap_or_else(|_| panic!("{port_var} is required (run scripts/dev/e2e.ps1)"))
        .parse()
        .unwrap();
    ConnectionConfig {
        host: std::env::var("TEST_REDIS_HOST").expect("TEST_REDIS_HOST is required"),
        port,
        auth: None,
        username: None,
        db: Some(0),
        name: Some(format!("stream write e2e ({port_var})")),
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

async fn xlen(state: &AppState, id: &str, key: &str) -> i64 {
    match cli(state, id, &format!("XLEN {key}")).await {
        RedisValue::Integer(value) => value,
        other => panic!("XLEN returned {other:?}"),
    }
}

fn test_key(name: &str) -> String {
    format!("stream-write:{name}:{}", uuid::Uuid::new_v4())
}

fn field(name: &[u8], value: &[u8]) -> StreamFieldInput {
    StreamFieldInput {
        field_base64: STANDARD.encode(name),
        value_base64: STANDARD.encode(value),
    }
}

fn locator(key: &str, id: &str, index: usize, name: &[u8]) -> ValueRef {
    serde_json::from_value(serde_json::json!({
        "kind": "streamField",
        "keyBase64": STANDARD.encode(key),
        "id": id,
        "index": index,
        "fieldBase64": STANDARD.encode(name),
    }))
    .unwrap()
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

/* ── 字段级重取 ───────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn refetch_by_index_reaches_the_second_duplicate_field_and_never_returns_empty() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("refetch");

        let id = stream_add(
            &state,
            conn,
            &key,
            "*",
            &[field(b"a", b"1"), field(b"a", b"2"), field(b"b", b"3")],
        )
        .await
        .unwrap_or_else(|err| panic!("{server}: XADD failed: {err:?}"));

        // 按名字定位会拿到第一个 `a`；按下标拿到的必须是第二个
        let second = get_full_value(&state, conn, &locator(&key, &id, 1, b"a"))
            .await
            .unwrap();
        assert_eq!(second.text.as_deref(), Some("2"), "{server}");
        let first = get_full_value(&state, conn, &locator(&key, &id, 0, b"a"))
            .await
            .unwrap();
        assert_eq!(first.text.as_deref(), Some("1"), "{server}");

        let mismatch = fault(get_full_value(&state, conn, &locator(&key, &id, 1, b"b")).await);
        assert_eq!(mismatch.code, "redis.stream_field_mismatch", "{server}");
        let beyond = fault(get_full_value(&state, conn, &locator(&key, &id, 3, b"a")).await);
        assert_eq!(beyond.code, "redis.stream_field_missing", "{server}");

        assert_eq!(
            stream_delete(&state, conn, &key, std::slice::from_ref(&id))
                .await
                .unwrap(),
            1
        );
        let gone = fault(get_full_value(&state, conn, &locator(&key, &id, 1, b"a")).await);
        assert_eq!(gone.code, "redis.stream_entry_missing", "{server}");

        // key 整个没了也是「条目已不存在」，不是空值
        cli(&state, conn, &format!("DEL {key}")).await;
        let no_key = fault(get_full_value(&state, conn, &locator(&key, &id, 0, b"a")).await);
        assert_eq!(no_key.code, "redis.stream_entry_missing", "{server}");
        close_connection(&state, conn).await.unwrap();
    }
}

/* ── XADD ─────────────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn explicit_ids_must_exceed_the_last_generated_id_including_deleted_entries() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("xadd-id");
        let one = [field(b"f", b"v")];

        assert_eq!(
            stream_add(&state, conn, &key, "5-1", &one).await.unwrap(),
            "5-1"
        );
        assert_eq!(
            stream_add(&state, conn, &key, "10-1", &one).await.unwrap(),
            "10-1"
        );
        // 删掉最大的那条：表里能看到的最大 ID 变回 5-1，但 last-generated-id 仍是 10-1
        assert_eq!(
            stream_delete(&state, conn, &key, &["10-1".into()])
                .await
                .unwrap(),
            1
        );

        for id in ["7-1", "10-1", "5-1"] {
            let error = fault(stream_add(&state, conn, &key, id, &one).await);
            assert_eq!(error.code, "redis.stream_id_too_small", "{server} {id}");
            assert_eq!(error.detail, None, "英文原话不透出");
        }
        assert_eq!(xlen(&state, conn, &key).await, 1);
        assert_eq!(
            stream_add(&state, conn, &key, "10-2", &one).await.unwrap(),
            "10-2"
        );

        // 0-0：Redis 7 有专门的一句；Redis 5 归到「不大于栈顶」那一句。两边都不能透出英文
        let zero_key = test_key("xadd-zero");
        let zero = fault(stream_add(&state, conn, &zero_key, "0-0", &one).await);
        assert!(
            zero.code == "redis.stream_id_zero" || zero.code == "redis.stream_id_too_small",
            "{server}: {zero:?}"
        );
        assert_eq!(zero.detail, None, "{server}: 英文原话不透出");

        let bad = fault(stream_add(&state, conn, &key, "12", &one).await);
        assert_eq!(bad.code, "redis.stream_invalid_id");

        cli(&state, conn, &format!("DEL {key} {zero_key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/* ── XDEL ─────────────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn xdel_counts_only_entries_that_were_actually_deleted() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("xdel");
        let one = [field(b"f", b"v")];
        for id in ["1-1", "2-1", "3-1"] {
            stream_add(&state, conn, &key, id, &one).await.unwrap();
        }

        // 不存在的 ID 与重复的 ID 都不计
        let ids: Vec<String> = ["1-1", "3-1", "99-1", "1-1"]
            .iter()
            .map(|id| id.to_string())
            .collect();
        assert_eq!(
            stream_delete(&state, conn, &key, &ids).await.unwrap(),
            2,
            "{server}"
        );
        assert_eq!(xlen(&state, conn, &key).await, 1);

        // 校验在发出任何一块之前：坏 ID 混在里面就一条都不删
        let mixed = vec!["2-1".to_string(), "2".to_string()];
        let bad = fault(stream_delete(&state, conn, &key, &mixed).await);
        assert_eq!(bad.code, "redis.stream_invalid_id");
        assert_eq!(xlen(&state, conn, &key).await, 1);

        let too_many: Vec<String> = (0..10_001).map(|index| format!("{index}-0")).collect();
        let refused = fault(stream_delete(&state, conn, &key, &too_many).await);
        assert_eq!(refused.code, "redis.stream_too_many_ids");
        assert_eq!(xlen(&state, conn, &key).await, 1);

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

/// 分块之后每一块的计数都要累加上，而不是只回最后一块。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn xdel_sums_the_counts_of_every_chunk() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let conn = &opened.connection_id;
    let key = test_key("xdel-chunks");
    let one = [field(b"f", b"v")];
    // 2,500 个 ID 分三块，存在的 1,200 条与不存在的交错散在三块里
    for ms in 1..=1_200 {
        stream_add(&state, conn, &key, &format!("{ms}-1"), &one)
            .await
            .unwrap();
    }
    let ids: Vec<String> = (1..=2_500)
        .map(|ms| {
            if ms % 2 == 0 && ms / 2 <= 1_200 {
                format!("{}-1", ms / 2)
            } else {
                format!("{}-9", ms)
            }
        })
        .collect();
    assert_eq!(
        stream_delete(&state, conn, &key, &ids).await.unwrap(),
        1_200
    );
    assert_eq!(xlen(&state, conn, &key).await, 0);

    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

/* ── XTRIM ────────────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn exact_maxlen_deletes_exactly_what_the_estimate_says() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let key = test_key("xtrim-maxlen");
        let one = [field(b"f", b"v")];
        for _ in 0..10 {
            stream_add(&state, conn, &key, "*", &one).await.unwrap();
        }

        // 试算口径：max(0, 当前长度 − N)
        for (keep, expected, left) in [(20, 0, 10), (4, 6, 4), (4, 0, 4)] {
            let deleted = stream_trim(
                &state,
                conn,
                &key,
                StreamTrimStrategy::MaxLen,
                &keep.to_string(),
                false,
                None,
            )
            .await
            .unwrap_or_else(|err| panic!("{server}: MAXLEN {keep} failed: {err:?}"));
            assert_eq!(deleted, expected, "{server}: MAXLEN {keep}");
            assert_eq!(xlen(&state, conn, &key).await, left, "{server}");
        }

        // 近似模式只保证「最多这么多」
        let approximate = stream_trim(
            &state,
            conn,
            &key,
            StreamTrimStrategy::MaxLen,
            "0",
            true,
            None,
        )
        .await
        .unwrap_or_else(|err| panic!("{server}: MAXLEN ~ 0 failed: {err:?}"));
        assert!(approximate <= 4, "{server}: {approximate}");

        let bad = fault(
            stream_trim(
                &state,
                conn,
                &key,
                StreamTrimStrategy::MaxLen,
                "-1",
                false,
                None,
            )
            .await,
        );
        assert_eq!(bad.code, "redis.stream_invalid_threshold");

        cli(&state, conn, &format!("DEL {key}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn minid_is_unsupported_on_redis_5_and_trims_by_time_on_redis_7() {
    let one = [field(b"f", b"v")];

    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_5_PORT").await;
    let conn = &opened.connection_id;
    let capability = &opened.capabilities[&CapabilityId::XtrimMinId];
    assert_eq!(capability.state, CapabilityState::Unsupported);
    assert!(!capability.usable);
    assert!(
        matches!(&capability.reason, tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::NeedsVersion { min, .. } if min == "6.2"),
        "{:?}",
        capability.reason
    );
    let key = test_key("xtrim-minid-5");
    for id in ["1-1", "2-1"] {
        stream_add(&state, conn, &key, id, &one).await.unwrap();
    }
    // 入口守卫在发命令之前拦下：数据不动
    let refused = fault(
        stream_trim(
            &state,
            conn,
            &key,
            StreamTrimStrategy::MinId,
            "2",
            false,
            None,
        )
        .await,
    );
    assert_eq!(refused.code, "redis.capability_unsupported");
    assert_eq!(
        refused.args,
        refused_args(CapabilityId::XtrimMinId, &capability.reason)
    );
    assert_eq!(xlen(&state, conn, &key).await, 2);

    // 判断错了的情形（认不出的兼容实现得 unknown、照常发）：服务端回语法错误，
    // 本次按能力不足报告并在会话内降级，不会删错
    {
        let sessions = state.sessions.lock().await;
        sessions.get(conn.as_str()).unwrap().runtime.set_capability(
            CapabilityId::XtrimMinId,
            Capability {
                state: CapabilityState::Unknown,
                usable: true,
                reason: tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::RejectedAtRuntime,
            },
        );
    }
    let rejected = fault(
        stream_trim(
            &state,
            conn,
            &key,
            StreamTrimStrategy::MinId,
            "2",
            false,
            None,
        )
        .await,
    );
    assert_eq!(rejected.code, "redis.capability_unsupported");
    assert_eq!(xlen(&state, conn, &key).await, 2);
    let degraded = {
        let sessions = state.sessions.lock().await;
        sessions
            .get(conn.as_str())
            .unwrap()
            .runtime
            .capability(CapabilityId::XtrimMinId)
    };
    assert_eq!(degraded.state, CapabilityState::Unsupported);
    assert!(!degraded.usable);
    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();

    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let conn = &opened.connection_id;
    assert_eq!(
        opened.capabilities[&CapabilityId::XtrimMinId].state,
        CapabilityState::Supported
    );
    let key = test_key("xtrim-minid-7");
    for id in ["1-1", "2-1", "3-1", "4-1", "5-1"] {
        stream_add(&state, conn, &key, id, &one).await.unwrap();
    }
    // 只写毫秒按 <ms>-0：早于 3-0 的是 1-1、2-1
    let deleted = stream_trim(
        &state,
        conn,
        &key,
        StreamTrimStrategy::MinId,
        "3",
        false,
        None,
    )
    .await
    .unwrap();
    assert_eq!(deleted, 2);
    let deleted = stream_trim(
        &state,
        conn,
        &key,
        StreamTrimStrategy::MinId,
        "4-1",
        false,
        None,
    )
    .await
    .unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(xlen(&state, conn, &key).await, 2);
    cli(&state, conn, &format!("DEL {key}")).await;
    close_connection(&state, conn).await.unwrap();
}

/* ── 删空不删 key ─────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn emptying_a_stream_keeps_the_key_as_a_stream() {
    for server in SERVERS {
        let state = AppState::default();
        let opened = open(&state, server).await;
        let conn = &opened.connection_id;
        let one = [field(b"f", b"v")];

        let by_xdel = test_key("empty-xdel");
        let ids = [
            stream_add(&state, conn, &by_xdel, "*", &one).await.unwrap(),
            stream_add(&state, conn, &by_xdel, "*", &one).await.unwrap(),
        ];
        assert_eq!(
            stream_delete(&state, conn, &by_xdel, &ids).await.unwrap(),
            2
        );

        let by_xtrim = test_key("empty-xtrim");
        for _ in 0..3 {
            stream_add(&state, conn, &by_xtrim, "*", &one)
                .await
                .unwrap();
        }
        assert_eq!(
            stream_trim(
                &state,
                conn,
                &by_xtrim,
                StreamTrimStrategy::MaxLen,
                "0",
                false,
                None
            )
            .await
            .unwrap(),
            3
        );

        for key in [&by_xdel, &by_xtrim] {
            let kind = cli(&state, conn, &format!("TYPE {key}")).await;
            assert!(
                matches!(&kind, RedisValue::String(name) if name == "stream"),
                "{server}: {key} is {kind:?}"
            );
            assert_eq!(xlen(&state, conn, key).await, 0, "{server}: {key}");
        }
        cli(&state, conn, &format!("DEL {by_xdel} {by_xtrim}")).await;
        close_connection(&state, conn).await.unwrap();
    }
}

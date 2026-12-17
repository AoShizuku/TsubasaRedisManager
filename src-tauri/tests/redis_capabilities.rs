//! 服务端身份与能力探测的端到端矩阵。默认忽略，由 npm run e2e 运行。
//!
//! 身份字段与能力结论只能对着真实服务端定：Valkey 的 `redis_version` 是兼容声明、
//! KeyDB 只靠一行 `features` 认出来、Dragonfly 的版本号带 `df-v` 前缀 —— 这些都是在
//! 这里实测后才写进 `services/capabilities.rs` 的。见 doc/backend/capabilities.md。

use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serial_test::serial;
use tsubasa_redis_manager_lib::error::AppError;
use tsubasa_redis_manager_lib::models::{
    ConnectionConfig, ConnectionOpened, RedisValue, TtlCondition, TtlMode,
};
use tsubasa_redis_manager_lib::services::capabilities::{
    Capability, CapabilityChangeEvent, CapabilityId, CapabilityReason, CapabilityState,
    ServerFlavor,
};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::task::{apply_ttl_for_connection, TtlSpec};
use tsubasa_redis_manager_lib::services::values::{
    create_key, set_key_ttl, set_string_value, CreateKeyValue, KeyExpiry,
};
use tsubasa_redis_manager_lib::state::AppState;

fn port(var: &str) -> u16 {
    std::env::var(var)
        .unwrap_or_else(|_| panic!("{var} is required (run npm run e2e)"))
        .parse()
        .unwrap()
}

fn config(port_var: &str) -> ConnectionConfig {
    ConnectionConfig {
        host: std::env::var("TEST_REDIS_HOST").expect("TEST_REDIS_HOST is required"),
        port: port(port_var),
        auth: None,
        username: None,
        db: None,
        name: Some(format!("capabilities e2e ({port_var})")),
        separator: None,
        connection_read_only: Some(false),
        cluster: None,
        ssl_options: None,
        ssh_options: None,
        sentinel_options: None,
    }
}

fn state_of(opened: &ConnectionOpened, id: CapabilityId) -> CapabilityState {
    opened.capabilities[&id].state
}

/// `"9.2.2"` → `(9, 2)`。矩阵里的镜像 tag 只钉到次版本或干脆是主版本，各机器上缓存的不一定是同一个版本：
/// 依赖小版本的期望值按服务端报的版本定，不按 tag 定。
fn major_minor(version: &str) -> (u32, u32) {
    let mut parts = version
        .split('.')
        .map(|part| part.parse().unwrap_or_else(|_| panic!("version {version}")));
    (parts.next().unwrap(), parts.next().unwrap_or(0))
}

/// redis:7-alpine 是 7.4：除了 Redis 8 才有的 HSETEX、XNACK（8.8）与 XACKDEL / XDELEX / XTRIM 策略（8.2），其余全部支持。
fn assert_redis_7_4_baseline(opened: &ConnectionOpened) {
    for (id, capability) in &opened.capabilities {
        let expected = if matches!(
            id,
            CapabilityId::HashSetEx
                | CapabilityId::Xnack
                | CapabilityId::Xackdel
                | CapabilityId::StreamRefPolicy
                | CapabilityId::XtrimRefPolicy
        ) {
            CapabilityState::Unsupported
        } else {
            CapabilityState::Supported
        };
        assert_eq!(
            capability.state, expected,
            "{id:?}: {:?}",
            capability.reason
        );
    }
    // 7.4 没有这条命令，COMMAND INFO 先于 since 表给出结论
    let set_ex = &opened.capabilities[&CapabilityId::HashSetEx];
    assert_eq!(
        set_ex.reason,
        tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::CommandMissing {
            command: "HSETEX"
        }
    );
    let nack = &opened.capabilities[&CapabilityId::Xnack];
    assert_eq!(
        nack.reason,
        tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::CommandMissing {
            command: "XNACK"
        }
    );
    let policy = &opened.capabilities[&CapabilityId::StreamRefPolicy];
    assert_eq!(
        policy.reason,
        CapabilityReason::CommandMissing { command: "XDELEX" }
    );
    // XTRIM 命令在，但策略参数是 Redis 8.2 才加的：参数级判据给出 NeedsVersion
    // （不钉镜像的小版本号，redis:7-alpine 会随 tag 更新）
    let trim_policy = &opened.capabilities[&CapabilityId::XtrimRefPolicy];
    assert!(
        matches!(
            &trim_policy.reason,
            CapabilityReason::NeedsVersion { flavor: "Redis", min, .. } if min == "8.2"
        ),
        "{:?}",
        trim_policy.reason
    );
}

/// Stream 的命令级能力：XAUTOCLAIM（6.2 起）在除 Redis 5 以外的整个矩阵上都有；XNACK（8.8）
/// 只有 Redis 8 有；XACKDEL 与 XDELEX（Redis 8.2）在 Redis 8 与 Valkey 9.2+ 有，其余实现没有。
fn assert_stream_commands(opened: &ConnectionOpened, ackdel_and_ref_policy: CapabilityState) {
    assert_eq!(
        state_of(opened, CapabilityId::Xautoclaim),
        CapabilityState::Supported,
        "{:?}",
        opened.capabilities[&CapabilityId::Xautoclaim].reason
    );
    let xnack = &opened.capabilities[&CapabilityId::Xnack];
    assert_eq!(
        xnack.state,
        CapabilityState::Unsupported,
        "{:?}",
        xnack.reason
    );
    assert!(!xnack.usable, "xnack");
    for id in [CapabilityId::Xackdel, CapabilityId::StreamRefPolicy] {
        let capability = &opened.capabilities[&id];
        assert_eq!(
            capability.state, ackdel_and_ref_policy,
            "{id:?}: {:?}",
            capability.reason
        );
        assert_eq!(
            capability.usable,
            ackdel_and_ref_policy == CapabilityState::Supported,
            "{id:?}"
        );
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

async fn get(state: &AppState, id: &str, key: &str) -> String {
    match cli(state, id, &format!("GET {key}")).await {
        RedisValue::String(value) => value,
        other => panic!("GET returned {other:?}"),
    }
}

async fn pttl(state: &AppState, id: &str, key: &str) -> i64 {
    match cli(state, id, &format!("PTTL {key}")).await {
        RedisValue::Integer(value) => value,
        other => panic!("PTTL returned {other:?}"),
    }
}

/// 保存后 TTL 还在、值已更新 —— STRING 保存的验收口径，三条路径共用。
async fn assert_save_keeps_ttl(state: &AppState, id: &str) {
    let key = format!("cap:keepttl:{}", uuid::Uuid::new_v4());
    cli(state, id, &format!("SET {key} before EX 600")).await;
    let saved = set_string_value(state, id, &key, &STANDARD.encode(b"after")).await;
    let ttl = pttl(state, id, &key).await;
    let value = get(state, id, &key).await;
    cli(state, id, &format!("DEL {key}")).await;

    saved.unwrap_or_else(|err| panic!("save should succeed: {err:?}"));
    assert!(ttl > 590_000, "TTL should survive the save, got {ttl}");
    assert_eq!(value, "after");
}

fn recording_sink(state: &AppState) -> Arc<Mutex<Vec<CapabilityChangeEvent>>> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let _ = state.capability_sink.set(Arc::new(move |event| {
        sink.lock().unwrap().push(event);
    }));
    events
}

async fn force_capability(state: &AppState, id: &str, which: CapabilityId, to: CapabilityState) {
    let sessions = state.sessions.lock().await;
    sessions.get(id).unwrap().runtime.set_capability(
        which,
        Capability {
            state: to,
            usable: true,
            reason: tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::RejectedAtRuntime,
        },
    );
}

/* ── 身份 ─────────────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn redis_7_baseline_is_supported_except_hsetex() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;

    assert_eq!(opened.server.flavor, ServerFlavor::Redis);
    assert_eq!(opened.server.version, opened.server.compat_version);
    assert_redis_7_4_baseline(&opened);
    close_connection(&state, &opened.connection_id)
        .await
        .unwrap();
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn redis_cluster_probes_one_node_like_a_standalone_redis_7() {
    let state = AppState::default();
    let mut cluster = config("PHASE2_CLUSTER_PORT");
    cluster.cluster = Some(true);
    let opened = open_connection(&state, cluster).await.unwrap();

    assert_eq!(opened.server.flavor, ServerFlavor::Redis);
    assert_redis_7_4_baseline(&opened);
    close_connection(&state, &opened.connection_id)
        .await
        .unwrap();
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn redis_8_is_fully_supported() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_8_PORT").await;

    assert_eq!(opened.server.flavor, ServerFlavor::Redis);
    assert!(opened.server.version.as_deref().unwrap().starts_with("8."));
    for (id, capability) in &opened.capabilities {
        assert_eq!(
            capability.state,
            CapabilityState::Supported,
            "{id:?}: {:?}",
            capability.reason
        );
    }
    close_connection(&state, &opened.connection_id)
        .await
        .unwrap();
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn valkey_is_judged_by_its_own_version() {
    for (port_var, major) in [("TEST_VALKEY_8_PORT", "8."), ("TEST_VALKEY_9_PORT", "9.")] {
        let state = AppState::default();
        let opened = open(&state, port_var).await;

        assert_eq!(opened.server.flavor, ServerFlavor::Valkey);
        let version = opened.server.version.clone().unwrap();
        assert!(version.starts_with(major), "{port_var}: {version}");
        // Valkey 8 起 redis_version 固定报 7.2.4，按它判会判反
        assert_ne!(opened.server.version, opened.server.compat_version);
        assert_eq!(
            state_of(&opened, CapabilityId::ExpireConditions),
            CapabilityState::Supported
        );
        assert_eq!(
            state_of(&opened, CapabilityId::SetKeepTtl),
            CapabilityState::Supported
        );
        assert_eq!(
            state_of(&opened, CapabilityId::XtrimMinId),
            CapabilityState::Supported
        );
        // 字段 TTL 与 HSETEX 都是 Valkey 9 加的；按 redis_version 7.2.4 判两个版本都会判成没有
        let hash = if major == "9." {
            CapabilityState::Supported
        } else {
            CapabilityState::Unsupported
        };
        assert_eq!(state_of(&opened, CapabilityId::HashFieldTtl), hash);
        assert_eq!(state_of(&opened, CapabilityId::HashSetEx), hash);
        // XACKDEL 与 XDELEX 是 Valkey 9.2 加的：按实际版本判，不按主版本 —— 9.0 / 9.1 没有
        let stream = if major_minor(&version) >= (9, 2) {
            CapabilityState::Supported
        } else {
            CapabilityState::Unsupported
        };
        assert_stream_commands(&opened, stream);
        // Valkey 9.2 有 XDELEX 却还不认 XTRIM 的策略参数（9.2.2 实测 syntax error）；
        // since 里没登记 Valkey，按未知处理、未知时禁用
        let trim_policy = &opened.capabilities[&CapabilityId::XtrimRefPolicy];
        assert_eq!(
            trim_policy.state,
            CapabilityState::Unknown,
            "{:?}",
            trim_policy.reason
        );
        assert!(!trim_policy.usable);
        assert!(matches!(
            &trim_policy.reason,
            CapabilityReason::FlavorUnregistered { server, .. } if server.starts_with("Valkey ")
        ));
        assert_save_keeps_ttl(&state, &opened.connection_id).await;
        close_connection(&state, &opened.connection_id)
            .await
            .unwrap();
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn keydb_is_recognised_and_unregistered_arguments_stay_unknown() {
    let state = AppState::default();
    let opened = open(&state, "TEST_KEYDB_PORT").await;

    assert_eq!(opened.server.flavor, ServerFlavor::Keydb);
    // KeyDB 不在 since 表里：没把握就是 unknown，按各项的「未知时」策略处理
    let expire = &opened.capabilities[&CapabilityId::ExpireConditions];
    assert_eq!(expire.state, CapabilityState::Unknown);
    assert!(!expire.usable);
    let keep = &opened.capabilities[&CapabilityId::SetKeepTtl];
    assert_eq!(keep.state, CapabilityState::Unknown);
    assert!(keep.usable);
    let trim = &opened.capabilities[&CapabilityId::XtrimMinId];
    assert_eq!(trim.state, CapabilityState::Unknown);
    assert!(trim.usable);
    // 没有这两条命令：COMMAND INFO 把结论推到不支持，不必等 since 表
    assert_eq!(
        state_of(&opened, CapabilityId::HashFieldTtl),
        CapabilityState::Unsupported
    );
    assert_eq!(
        state_of(&opened, CapabilityId::HashSetEx),
        CapabilityState::Unsupported
    );
    // 命令级判据只看 COMMAND INFO：KeyDB 6.3 有 XAUTOCLAIM
    assert_stream_commands(&opened, CapabilityState::Unsupported);
    // XTRIM 的策略参数没在 since 里登记 KeyDB：unknown，未知时禁用
    let trim_policy = &opened.capabilities[&CapabilityId::XtrimRefPolicy];
    assert_eq!(trim_policy.state, CapabilityState::Unknown);
    assert!(!trim_policy.usable);
    // 未知时按 supported 发 KEEPTTL —— KeyDB 6.3 实际支持它
    assert_save_keeps_ttl(&state, &opened.connection_id).await;
    close_connection(&state, &opened.connection_id)
        .await
        .unwrap();
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn dragonfly_is_recognised_by_its_own_version_field() {
    let state = AppState::default();
    let opened = open(&state, "TEST_DRAGONFLY_PORT").await;

    assert_eq!(opened.server.flavor, ServerFlavor::Dragonfly);
    let version = opened.server.version.clone().unwrap();
    assert!(
        version.chars().next().is_some_and(|c| c.is_ascii_digit()),
        "df-v 前缀要剥掉：{version}"
    );
    assert_eq!(
        state_of(&opened, CapabilityId::Scripting),
        CapabilityState::Supported
    );
    assert_eq!(
        state_of(&opened, CapabilityId::ExpireConditions),
        CapabilityState::Unknown
    );
    // 没登记 Dragonfly：XTRIM 在 COMMAND INFO 里，参数级结论是 unknown，未知时照常尝试
    let trim = &opened.capabilities[&CapabilityId::XtrimMinId];
    assert_eq!(trim.state, CapabilityState::Unknown, "{:?}", trim.reason);
    assert!(trim.usable);
    // 有 HEXPIRE、HTTL，却没有 HPERSIST：按 HPERSIST 判，字段 TTL 不可用
    let field_ttl = &opened.capabilities[&CapabilityId::HashFieldTtl];
    assert_eq!(field_ttl.state, CapabilityState::Unsupported);
    assert_eq!(
        field_ttl.reason,
        tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::CommandMissing {
            command: "HPERSIST"
        }
    );
    // HSETEX 在 COMMAND INFO 里，没登记 since：unknown，照常尝试（实测 KEEPTTL 生效）
    let set_ex = &opened.capabilities[&CapabilityId::HashSetEx];
    assert_eq!(
        set_ex.state,
        CapabilityState::Unknown,
        "{:?}",
        set_ex.reason
    );
    assert!(set_ex.usable);
    assert_stream_commands(&opened, CapabilityState::Unsupported);
    // XTRIM 在 COMMAND INFO 里，没登记 Dragonfly：unknown，未知时禁用
    let trim_policy = &opened.capabilities[&CapabilityId::XtrimRefPolicy];
    assert_eq!(trim_policy.state, CapabilityState::Unknown);
    assert!(!trim_policy.usable);
    assert_save_keeps_ttl(&state, &opened.connection_id).await;
    close_connection(&state, &opened.connection_id)
        .await
        .unwrap();
}

/* ── STRING 保存的三条路径 ────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn redis_5_saves_through_the_script_and_keeps_the_ttl() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_5_PORT").await;

    assert_eq!(
        opened.server.version.as_deref().map(|v| &v[..2]),
        Some("5.")
    );
    assert_eq!(
        state_of(&opened, CapabilityId::SetKeepTtl),
        CapabilityState::Unsupported
    );
    assert_eq!(
        state_of(&opened, CapabilityId::Scripting),
        CapabilityState::Supported
    );
    // MINID 是 6.2 加的；Redis 5 的 XTRIM 只认 MAXLEN
    let trim = &opened.capabilities[&CapabilityId::XtrimMinId];
    assert_eq!(trim.state, CapabilityState::Unsupported);
    assert!(!trim.usable);
    // XAUTOCLAIM 是 6.2 加的命令，XNACK 是 8.8，XACKDEL / XDELEX / XTRIM 策略是 8.2
    for id in [
        CapabilityId::Xautoclaim,
        CapabilityId::Xnack,
        CapabilityId::Xackdel,
        CapabilityId::StreamRefPolicy,
        CapabilityId::XtrimRefPolicy,
    ] {
        let capability = &opened.capabilities[&id];
        assert_eq!(capability.state, CapabilityState::Unsupported, "{id:?}");
        assert!(!capability.usable, "{id:?}");
    }
    assert_eq!(
        state_of(&opened, CapabilityId::HashFieldTtl),
        CapabilityState::Unsupported
    );
    assert_eq!(
        state_of(&opened, CapabilityId::HashSetEx),
        CapabilityState::Unsupported
    );
    assert_save_keeps_ttl(&state, &opened.connection_id).await;

    // 没有 TTL 的 key 保存后仍然没有 TTL —— 脚本只在 ttl > 0 时补 PEXPIRE
    let key = format!("cap:persist:{}", uuid::Uuid::new_v4());
    cli(&state, &opened.connection_id, &format!("SET {key} before")).await;
    set_string_value(&state, &opened.connection_id, &key, &STANDARD.encode(b"x"))
        .await
        .unwrap();
    assert_eq!(pttl(&state, &opened.connection_id, &key).await, -1);
    cli(&state, &opened.connection_id, &format!("DEL {key}")).await;
    close_connection(&state, &opened.connection_id)
        .await
        .unwrap();
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn redis_5_refuses_to_save_when_scripting_is_also_unusable() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_5_PORT").await;
    let id = &opened.connection_id;
    {
        let sessions = state.sessions.lock().await;
        sessions.get(id).unwrap().runtime.set_capability(
            CapabilityId::Scripting,
            Capability {
                state: CapabilityState::Unsupported,
                usable: false,
                reason: tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::RejectedAtRuntime,
            },
        );
    }

    let key = format!("cap:refuse:{}", uuid::Uuid::new_v4());
    cli(&state, id, &format!("SET {key} before EX 600")).await;
    let saved = set_string_value(&state, id, &key, &STANDARD.encode(b"after")).await;
    let value = get(&state, id, &key).await;
    let ttl = pttl(&state, id, &key).await;
    cli(&state, id, &format!("DEL {key}")).await;

    // 绝不退回裸 SET 悄悄清掉 TTL：值不变、TTL 不变、明确报错
    let payload = saved.expect_err("save must be refused").payload();
    assert_eq!(payload.code, "redis.string_keep_ttl_unavailable");
    assert_eq!(value, "before");
    assert!(ttl > 590_000);
    close_connection(&state, id).await.unwrap();
}

/* ── 运行时降级 ───────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn an_unknown_keepttl_rejected_by_the_server_degrades_without_retrying() {
    let state = AppState::default();
    let events = recording_sink(&state);
    let opened = open(&state, "TEST_REDIS_5_PORT").await;
    let id = &opened.connection_id;
    // 模拟认不出的兼容实现：setKeepTtl 未知时照常发 KEEPTTL
    force_capability(
        &state,
        id,
        CapabilityId::SetKeepTtl,
        CapabilityState::Unknown,
    )
    .await;

    let key = format!("cap:degrade:{}", uuid::Uuid::new_v4());
    cli(&state, id, &format!("SET {key} before EX 600")).await;
    let first = set_string_value(&state, id, &key, &STANDARD.encode(b"after")).await;
    let untouched = get(&state, id, &key).await;

    // 本次按失败报告，不换路径悄悄重做
    let payload = first
        .expect_err("KEEPTTL is a syntax error on Redis 5")
        .payload();
    assert_eq!(payload.code, "redis.capability_unsupported");
    assert_eq!(untouched, "before");
    {
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].connection_id, *id);
        assert_eq!(events[0].id, CapabilityId::SetKeepTtl);
        assert_eq!(events[0].capability.state, CapabilityState::Unsupported);
    }

    // 下一次保存走脚本路径，TTL 照样保留
    set_string_value(&state, id, &key, &STANDARD.encode(b"after"))
        .await
        .unwrap();
    assert!(pttl(&state, id, &key).await > 590_000);
    cli(&state, id, &format!("DEL {key}")).await;
    close_connection(&state, id).await.unwrap();
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn redis_6_has_keepttl_but_no_expire_conditions() {
    let state = AppState::default();
    let events = recording_sink(&state);
    let opened = open(&state, "TEST_REDIS_LEGACY_PORT").await;
    let id = &opened.connection_id;

    let expire = &opened.capabilities[&CapabilityId::ExpireConditions];
    assert_eq!(expire.state, CapabilityState::Unsupported);
    assert!(
        matches!(&expire.reason, tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::NeedsVersion { flavor: "Redis", min, .. } if min == "7.0"),
        "{:?}",
        expire.reason
    );
    assert_eq!(
        state_of(&opened, CapabilityId::SetKeepTtl),
        CapabilityState::Supported
    );
    // redis:6-alpine 是 6.2.x，MINID 正好在这个版本加入
    assert_eq!(
        state_of(&opened, CapabilityId::XtrimMinId),
        CapabilityState::Supported
    );
    assert_eq!(
        state_of(&opened, CapabilityId::HashFieldTtl),
        CapabilityState::Unsupported
    );
    assert_eq!(
        state_of(&opened, CapabilityId::HashSetEx),
        CapabilityState::Unsupported
    );
    assert_stream_commands(&opened, CapabilityState::Unsupported);
    let trim_policy = &opened.capabilities[&CapabilityId::XtrimRefPolicy];
    assert_eq!(trim_policy.state, CapabilityState::Unsupported);
    assert!(!trim_policy.usable);
    assert_save_keeps_ttl(&state, id).await;

    // 判据写错时（这里强行判成可用）：整批同样失败，按任务失败报告并降级，
    // 而不是记成一串 failed
    force_capability(
        &state,
        id,
        CapabilityId::ExpireConditions,
        CapabilityState::Supported,
    )
    .await;
    let key = format!("cap:nx:{}", uuid::Uuid::new_v4());
    cli(&state, id, &format!("SET {key} v")).await;
    let spec = TtlSpec {
        mode: TtlMode::Relative,
        value: Some(600),
        condition: Some(TtlCondition::Nx),
    };
    let result =
        apply_ttl_for_connection(&state, id, std::slice::from_ref(&key), None, &spec, false).await;
    cli(&state, id, &format!("DEL {key}")).await;
    close_connection(&state, id).await.unwrap();

    let error = result.expect_err("EXPIRE NX is unknown on Redis 6");
    assert_eq!(error.payload().code, "redis.capability_unsupported");
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].id, CapabilityId::ExpireConditions);
}

/* ── 权限 ─────────────────────────────────────────────── */

/// 在单机 Redis 7 上建一个 ACL 用户并以它的身份开会话。`reset` 让上一次断言失败
/// 残留的同名用户不影响这一次；断言前先拆用户。
async fn open_as_acl_user(
    name: &str,
    rules: &str,
) -> (AppState, Result<ConnectionOpened, AppError>) {
    let admin_state = AppState::default();
    let admin = open(&admin_state, "TEST_REDIS_PORT").await;
    let line = format!("ACL SETUSER {name} reset on >pw ~* &* {rules}");
    cli(&admin_state, &admin.connection_id, &line).await;

    let state = AppState::default();
    let mut user = config("TEST_REDIS_PORT");
    user.username = Some(name.into());
    user.auth = Some("pw".into());
    let opened = open_connection(&state, user).await;
    (state, opened)
}

async fn drop_acl_user(name: &str) {
    let state = AppState::default();
    let admin = open(&state, "TEST_REDIS_PORT").await;
    cli(&state, &admin.connection_id, &format!("ACL DELUSER {name}")).await;
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn a_user_denied_command_still_connects_with_command_capabilities_unknown() {
    let (_state, opened) = open_as_acl_user("cap-nocommand", "+@all -command").await;
    drop_acl_user("cap-nocommand").await;

    let opened = opened.expect("a denied COMMAND is not a reason to fail the connection");
    let scripting = &opened.capabilities[&CapabilityId::Scripting];
    assert_eq!(scripting.state, CapabilityState::Unknown);
    assert!(scripting.usable);
    assert_eq!(
        scripting.reason,
        tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::ProbeDenied
    );
    // 同为命令级判据，未知时禁用的两项就不能用：挡住的代价只是少一组选项
    for id in [CapabilityId::Xackdel, CapabilityId::StreamRefPolicy] {
        let capability = &opened.capabilities[&id];
        assert_eq!(capability.state, CapabilityState::Unknown, "{id:?}");
        assert!(!capability.usable, "{id:?}");
    }
    // 参数级能力的判据是版本号，不受 COMMAND 被拒影响
    assert_eq!(
        state_of(&opened, CapabilityId::ExpireConditions),
        CapabilityState::Supported
    );
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.mjs server matrix"]
async fn a_denied_command_is_a_permission_error_not_an_unsupported_one() {
    let (state, opened) = open_as_acl_user("cap-noexpire", "+@all -expire -set").await;
    let outcome = async {
        let opened = opened.expect("ACL user should connect");
        let id = opened.connection_id.clone();
        let key = format!("cap:acl:{}", uuid::Uuid::new_v4());
        let ttl = set_key_ttl(&state, &id, &key, TtlMode::Relative, Some(60)).await;
        // 脚本里被拒的是脚本调用的那条命令，不是 EVAL
        let value: CreateKeyValue = serde_json::from_value(
            serde_json::json!({"type": "string", "valueBase64": STANDARD.encode(b"v")}),
        )
        .unwrap();
        let created = create_key(&state, &id, &key, value, KeyExpiry::Persist).await;
        (opened, ttl, created)
    }
    .await;
    drop_acl_user("cap-noexpire").await;
    let (opened, ttl, created) = outcome;

    // 能力不看权限：服务端支持 EXPIRE NX，只是这个用户不能执行
    assert_eq!(
        state_of(&opened, CapabilityId::ExpireConditions),
        CapabilityState::Supported
    );
    let error = ttl.expect_err("EXPIRE is denied for this user");
    assert!(
        matches!(&error, AppError::PermissionDenied { command: Some(command), .. } if command == "EXPIRE"),
        "{error:?}"
    );
    assert_eq!(
        error.payload().args.get("command"),
        Some(&tsubasa_redis_manager_lib::error::ErrorArg::from("EXPIRE"))
    );
    let error = created.expect_err("SET inside the script is denied");
    assert!(
        matches!(&error, AppError::PermissionDenied { command: Some(command), .. } if command == "SET"),
        "{error:?}"
    );
}

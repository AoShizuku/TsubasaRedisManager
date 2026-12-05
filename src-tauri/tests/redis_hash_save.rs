//! Hash 字段保存与改名的端到端测试：覆盖字段值不能顺手清掉字段 TTL。默认忽略，由 scripts/dev/e2e.ps1 运行。
//!
//! 覆盖字段值的 `HSET` 会清掉该字段的 TTL（Redis 7.4+ / Valkey 9 / Dragonfly 实测），
//! 所以保存按能力走 `HSETEX … KEEPTTL` 或脚本，见 doc/backend/capabilities.md「Hash 保存」。
//! 每条路径都只能对着真实服务端验证：脚本里「不认识这条命令」的回复形状、Dragonfly 缺哪些
//! 字段 TTL 命令，单元测试一个都喂不出来。

use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serial_test::serial;
use tsubasa_redis_manager_lib::error::AppError;
use tsubasa_redis_manager_lib::models::{ConnectionConfig, ConnectionOpened, RedisValue};
use tsubasa_redis_manager_lib::services::capabilities::{
    Capability, CapabilityChangeEvent, CapabilityId, CapabilityState,
};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::values::{rename_hash_field, set_hash_field};
use tsubasa_redis_manager_lib::state::AppState;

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
        db: None,
        name: Some(format!("hash save e2e ({port_var})")),
        separator: None,
        connection_read_only: Some(false),
        cluster: None,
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

async fn hget(state: &AppState, id: &str, key: &str, field: &str) -> Option<String> {
    match cli(state, id, &format!("HGET {key} {field}")).await {
        RedisValue::String(value) => Some(value),
        RedisValue::Null => None,
        other => panic!("HGET returned {other:?}"),
    }
}

/// 字段的到期时刻（毫秒）：-1 没有 TTL，-2 字段不存在。
async fn expire_time(state: &AppState, id: &str, key: &str, field: &str) -> i64 {
    match cli(state, id, &format!("HPEXPIRETIME {key} FIELDS 1 {field}")).await {
        RedisValue::Array(items) => match items.first() {
            Some(RedisValue::Integer(value)) => *value,
            other => panic!("HPEXPIRETIME returned {other:?}"),
        },
        other => panic!("HPEXPIRETIME returned {other:?}"),
    }
}

async fn pttl(state: &AppState, id: &str, key: &str) -> i64 {
    match cli(state, id, &format!("PTTL {key}")).await {
        RedisValue::Integer(value) => value,
        other => panic!("PTTL returned {other:?}"),
    }
}

fn b64(text: &str) -> String {
    STANDARD.encode(text.as_bytes())
}

async fn force_capability(
    state: &AppState,
    id: &str,
    which: CapabilityId,
    to: CapabilityState,
    usable: bool,
) {
    let sessions = state.sessions.lock().await;
    sessions.get(id).unwrap().runtime.set_capability(
        which,
        Capability {
            state: to,
            usable,
            reason: tsubasa_redis_manager_lib::services::capabilities::CapabilityReason::RejectedAtRuntime,
        },
    );
}

fn recording_sink(state: &AppState) -> Arc<Mutex<Vec<CapabilityChangeEvent>>> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let _ = state.capability_sink.set(Arc::new(move |event| {
        sink.lock().unwrap().push(event);
    }));
    events
}

/// 有字段 TTL 的服务端上的验收口径：编辑后到期时刻不变；改名后新字段的到期时刻与旧字段相同、
/// 旧字段消失；没有 TTL 的字段编辑、改名后仍然没有。
///
/// `slack` 是允许的到期时刻误差：Dragonfly 的字段 TTL 是秒级，且没有 `HPEXPIREAT`，
/// 改名只能按剩余秒数写回。其余服务端必须分毫不差。
async fn assert_field_ttl_survives_edit_and_rename(state: &AppState, id: &str, slack: i64) {
    let key = format!("hashsave:ttl:{}", uuid::Uuid::new_v4());
    cli(state, id, &format!("HSET {key} a 1 plain 2")).await;
    // 秒级的 HEXPIRE 是各家都有的写法（Dragonfly 没有 HPEXPIRE）
    cli(state, id, &format!("HEXPIRE {key} 600 FIELDS 1 a")).await;
    let before = expire_time(state, id, &key, "a").await;

    let saved = set_hash_field(state, id, &key, &b64("a"), &b64("edited"), None).await;
    let after_save = expire_time(state, id, &key, "a").await;
    let saved_value = hget(state, id, &key, "a").await;

    let renamed = rename_hash_field(state, id, &key, &b64("a"), &b64("moved"), &b64("v2")).await;
    let old_gone = expire_time(state, id, &key, "a").await;
    let after_rename = expire_time(state, id, &key, "moved").await;
    let moved_value = hget(state, id, &key, "moved").await;

    let plain_saved = set_hash_field(state, id, &key, &b64("plain"), &b64("x"), None).await;
    let plain_after_save = expire_time(state, id, &key, "plain").await;
    let plain_renamed =
        rename_hash_field(state, id, &key, &b64("plain"), &b64("plain2"), &b64("y")).await;
    let plain_after_rename = expire_time(state, id, &key, "plain2").await;
    cli(state, id, &format!("DEL {key}")).await;

    assert!(before > 0, "HEXPIRE should have set a TTL, got {before}");
    saved.unwrap_or_else(|err| panic!("save should succeed: {err:?}"));
    assert_eq!(after_save, before, "the save must keep the field's expiry");
    assert_eq!(saved_value.as_deref(), Some("edited"));

    renamed.unwrap_or_else(|err| panic!("rename should succeed: {err:?}"));
    assert_eq!(old_gone, -2, "the old field must be gone");
    assert!(
        (after_rename - before).abs() <= slack,
        "the renamed field must inherit the absolute expiry: before {before}, after {after_rename}"
    );
    assert_eq!(moved_value.as_deref(), Some("v2"));

    plain_saved.unwrap_or_else(|err| panic!("plain save should succeed: {err:?}"));
    assert_eq!(
        plain_after_save, -1,
        "a field without a TTL must not gain one"
    );
    plain_renamed.unwrap_or_else(|err| panic!("plain rename should succeed: {err:?}"));
    assert_eq!(plain_after_rename, -1);
}

/// 各服务端都要成立：改名后旧字段消失、新字段带新值；hash 里只有这一个字段时，
/// key 自己的 TTL 也不能丢（先删旧字段会连 key 一起删掉）。
async fn assert_rename_replaces_the_field_and_keeps_the_key_ttl(state: &AppState, id: &str) {
    let key = format!("hashsave:only:{}", uuid::Uuid::new_v4());
    cli(state, id, &format!("HSET {key} only 1")).await;
    cli(state, id, &format!("EXPIRE {key} 600")).await;

    let saved = set_hash_field(state, id, &key, &b64("only"), &b64("2"), None).await;
    let renamed = rename_hash_field(state, id, &key, &b64("only"), &b64("other"), &b64("3")).await;
    let old = hget(state, id, &key, "only").await;
    let new = hget(state, id, &key, "other").await;
    let ttl = pttl(state, id, &key).await;
    // 同名「改名」就是保存
    let same = rename_hash_field(state, id, &key, &b64("other"), &b64("other"), &b64("4")).await;
    let same_value = hget(state, id, &key, "other").await;
    cli(state, id, &format!("DEL {key}")).await;

    saved.unwrap_or_else(|err| panic!("save should succeed: {err:?}"));
    renamed.unwrap_or_else(|err| panic!("rename should succeed: {err:?}"));
    assert_eq!(old, None);
    assert_eq!(new.as_deref(), Some("3"));
    assert!(ttl > 590_000, "the key's own TTL must survive, got {ttl}");
    same.unwrap_or_else(|err| panic!("renaming to the same name should save: {err:?}"));
    assert_eq!(same_value.as_deref(), Some("4"));
}

/* ── 有字段 TTL 的服务端 ──────────────────────────────── */

/// Redis 7.4：有字段 TTL、没有 HSETEX —— 保存与改名都走脚本。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn redis_7_4_keeps_field_ttl_through_the_script() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let id = &opened.connection_id;
    assert_eq!(
        opened.capabilities[&CapabilityId::HashSetEx].state,
        CapabilityState::Unsupported
    );
    assert_eq!(
        opened.capabilities[&CapabilityId::HashFieldTtl].state,
        CapabilityState::Supported
    );
    assert_field_ttl_survives_edit_and_rename(&state, id, 0).await;
    assert_rename_replaces_the_field_and_keeps_the_key_ttl(&state, id).await;
    close_connection(&state, id).await.unwrap();
}

/// Redis 8 与 Valkey 9：保存走 HSETEX KEEPTTL，改名走脚本。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn redis_8_and_valkey_9_keep_field_ttl_through_hsetex() {
    for port_var in ["TEST_REDIS_8_PORT", "TEST_VALKEY_9_PORT"] {
        let state = AppState::default();
        let opened = open(&state, port_var).await;
        let id = &opened.connection_id;
        assert_eq!(
            opened.capabilities[&CapabilityId::HashSetEx].state,
            CapabilityState::Supported,
            "{port_var}"
        );
        assert_field_ttl_survives_edit_and_rename(&state, id, 0).await;
        assert_rename_replaces_the_field_and_keeps_the_key_ttl(&state, id).await;
        close_connection(&state, id).await.unwrap();
    }
}

/// Dragonfly：hashFieldTtl 判为不支持（缺 HPERSIST），但字段确实可以有 TTL。
/// 保存靠 HSETEX（未知时照常尝试），改名靠脚本里的 HTTL + HEXPIRE 退路（缺 HPEXPIREAT）。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn dragonfly_keeps_field_ttl_through_hsetex_and_the_script_fallback() {
    let state = AppState::default();
    let opened = open(&state, "TEST_DRAGONFLY_PORT").await;
    let id = &opened.connection_id;
    let set_ex = &opened.capabilities[&CapabilityId::HashSetEx];
    assert!(set_ex.usable, "{:?}", set_ex.reason);
    assert_field_ttl_survives_edit_and_rename(&state, id, 1000).await;
    assert_rename_replaces_the_field_and_keeps_the_key_ttl(&state, id).await;
    close_connection(&state, id).await.unwrap();
}

/* ── 没有字段 TTL 的服务端 ────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn servers_without_field_ttl_save_and_rename_as_before() {
    for port_var in [
        "TEST_REDIS_5_PORT",
        "TEST_REDIS_LEGACY_PORT",
        "TEST_VALKEY_8_PORT",
        "TEST_KEYDB_PORT",
    ] {
        let state = AppState::default();
        let opened = open(&state, port_var).await;
        let id = &opened.connection_id;
        assert_eq!(
            opened.capabilities[&CapabilityId::HashFieldTtl].state,
            CapabilityState::Unsupported,
            "{port_var}"
        );
        assert_rename_replaces_the_field_and_keeps_the_key_ttl(&state, id).await;

        // 没有脚本也能改名：服务端不可能有字段 TTL，HSET 新 + HDEL 旧不会丢什么
        force_capability(
            &state,
            id,
            CapabilityId::Scripting,
            CapabilityState::Unsupported,
            false,
        )
        .await;
        assert_rename_replaces_the_field_and_keeps_the_key_ttl(&state, id).await;
        close_connection(&state, id).await.unwrap();
    }
}

/// 字段 TTL 判断不了（unknown）时走脚本：服务端其实不认 HPEXPIRETIME，脚本按没有 TTL 写，
/// 而不是把「不认识这条命令」当成失败。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn an_unknown_field_ttl_on_an_old_server_writes_through_the_script() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_LEGACY_PORT").await;
    let id = &opened.connection_id;
    force_capability(
        &state,
        id,
        CapabilityId::HashFieldTtl,
        CapabilityState::Unknown,
        false,
    )
    .await;
    assert_rename_replaces_the_field_and_keeps_the_key_ttl(&state, id).await;
    close_connection(&state, id).await.unwrap();
}

/* ── 拒绝、降级与权限 ─────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn redis_7_4_refuses_when_scripting_is_unusable() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let id = &opened.connection_id;
    force_capability(
        &state,
        id,
        CapabilityId::Scripting,
        CapabilityState::Unsupported,
        false,
    )
    .await;

    let key = format!("hashsave:refuse:{}", uuid::Uuid::new_v4());
    cli(&state, id, &format!("HSET {key} a 1")).await;
    cli(&state, id, &format!("HEXPIRE {key} 600 FIELDS 1 a")).await;
    let before = expire_time(&state, id, &key, "a").await;
    let saved = set_hash_field(&state, id, &key, &b64("a"), &b64("2"), None).await;
    let renamed = rename_hash_field(&state, id, &key, &b64("a"), &b64("b"), &b64("3")).await;
    let value = hget(&state, id, &key, "a").await;
    let after = expire_time(&state, id, &key, "a").await;
    cli(&state, id, &format!("DEL {key}")).await;
    close_connection(&state, id).await.unwrap();

    // 绝不退回裸 HSET 悄悄清掉字段 TTL：值不变、TTL 不变、明确报错
    // cause 说的是脚本为什么不可用，前端把它接在句子后面
    for (result, code) in [
        (saved, "redis.hash_keep_ttl_unavailable"),
        (renamed, "redis.hash_rename_unavailable"),
    ] {
        let payload = result.expect_err("must be refused").payload();
        assert_eq!(payload.code, code);
        let cause = payload.cause.expect("why scripting is unusable");
        assert_eq!(cause.code, "redis.capability_unsupported");
    }
    assert_eq!(value.as_deref(), Some("1"));
    assert_eq!(after, before);
}

/// 判据写错时（这里强行把 7.4 的 HSETEX 判成可用）：本次按失败报告并降级，不换路径重做；
/// 下一次保存走脚本，字段 TTL 照样保留。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn an_hsetex_rejected_by_the_server_degrades_without_retrying() {
    let state = AppState::default();
    let events = recording_sink(&state);
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let id = &opened.connection_id;
    force_capability(
        &state,
        id,
        CapabilityId::HashSetEx,
        CapabilityState::Unknown,
        true,
    )
    .await;

    let key = format!("hashsave:degrade:{}", uuid::Uuid::new_v4());
    cli(&state, id, &format!("HSET {key} a 1")).await;
    cli(&state, id, &format!("HEXPIRE {key} 600 FIELDS 1 a")).await;
    let before = expire_time(&state, id, &key, "a").await;
    let first = set_hash_field(&state, id, &key, &b64("a"), &b64("2"), None).await;
    let untouched = hget(&state, id, &key, "a").await;
    let second = set_hash_field(&state, id, &key, &b64("a"), &b64("2"), None).await;
    let value = hget(&state, id, &key, "a").await;
    let after = expire_time(&state, id, &key, "a").await;
    cli(&state, id, &format!("DEL {key}")).await;
    close_connection(&state, id).await.unwrap();

    let payload = first.expect_err("HSETEX is unknown on Redis 7.4").payload();
    assert_eq!(payload.code, "redis.capability_unsupported");
    assert_eq!(untouched.as_deref(), Some("1"));
    {
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, CapabilityId::HashSetEx);
        assert_eq!(events[0].capability.state, CapabilityState::Unsupported);
    }
    second.unwrap_or_else(|err| panic!("the second save should go through the script: {err:?}"));
    assert_eq!(value.as_deref(), Some("2"));
    assert_eq!(after, before);
}

/// ACL 禁了读字段 TTL、却放行 HSET 的用户：脚本必须把权限错误抛出来，
/// 不能当成「服务端没有字段 TTL」照样 HSET —— 那就是静默清掉 TTL。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn a_denied_hpexpiretime_is_a_permission_error_not_a_silent_hset() {
    let user = "hashsave-nottl";
    let admin_state = AppState::default();
    let admin = open(&admin_state, "TEST_REDIS_PORT").await;
    let admin_id = &admin.connection_id;
    cli(
        &admin_state,
        admin_id,
        &format!("ACL SETUSER {user} reset on >pw ~* &* +@all -hpexpiretime"),
    )
    .await;
    let key = format!("hashsave:acl:{}", uuid::Uuid::new_v4());
    cli(&admin_state, admin_id, &format!("HSET {key} a 1")).await;
    cli(
        &admin_state,
        admin_id,
        &format!("HEXPIRE {key} 600 FIELDS 1 a"),
    )
    .await;
    let before = expire_time(&admin_state, admin_id, &key, "a").await;

    let state = AppState::default();
    let mut config = config("TEST_REDIS_PORT");
    config.username = Some(user.into());
    config.auth = Some("pw".into());
    let outcome = async {
        let opened = open_connection(&state, config).await?;
        let saved = set_hash_field(
            &state,
            &opened.connection_id,
            &key,
            &b64("a"),
            &b64("2"),
            None,
        )
        .await;
        let renamed = rename_hash_field(
            &state,
            &opened.connection_id,
            &key,
            &b64("a"),
            &b64("b"),
            &b64("3"),
        )
        .await;
        Ok::<_, AppError>((saved, renamed))
    }
    .await;

    let value = hget(&admin_state, admin_id, &key, "a").await;
    let after = expire_time(&admin_state, admin_id, &key, "a").await;
    cli(&admin_state, admin_id, &format!("DEL {key}")).await;
    cli(&admin_state, admin_id, &format!("ACL DELUSER {user}")).await;
    close_connection(&admin_state, admin_id).await.unwrap();

    let (saved, renamed) = outcome.expect("ACL user should connect");
    for result in [saved, renamed] {
        let error = result.expect_err("reading the field TTL is denied");
        assert!(
            matches!(&error, AppError::PermissionDenied { command: Some(command), .. } if command == "HPEXPIRETIME"),
            "{error:?}"
        );
    }
    assert_eq!(value.as_deref(), Some("1"));
    assert_eq!(after, before);
}

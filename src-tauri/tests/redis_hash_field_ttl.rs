//! Hash 字段 TTL 的端到端测试：分页带 TTL、单行与批量设置、新增字段带过期时间。
//! 默认忽略，由 scripts/dev/e2e.ps1 运行。
//!
//! 回复码（-2 / -1 / 0 / 1 / 2）、`HSETEX` 与脚本两条写法、能力降级与 ACL 拒绝的形状，
//! 都只能对着真实服务端验证。见 doc/backend/ipc-contract.md「Hash 字段 TTL」。

use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serial_test::serial;
use tsubasa_redis_manager_lib::error::{AppError, ErrorCode};
use tsubasa_redis_manager_lib::models::{
    ConnectionConfig, ConnectionOpened, RedisValue, TtlCondition, TtlMode,
};
use tsubasa_redis_manager_lib::services::capabilities::{
    Capability, CapabilityChangeEvent, CapabilityId, CapabilityState,
};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::values::{
    get_hash_entries, set_hash_field, set_hash_field_ttl, HashEntry, HashFieldInitialTtl,
    HashFieldTtlMode, HashFieldTtlOutcome,
};
use tsubasa_redis_manager_lib::state::AppState;

/// 有完整字段 TTL 的服务端：Redis 7.4（TEST_REDIS_PORT 是 redis:7-alpine）、Redis 8、Valkey 9。
const FIELD_TTL_SERVERS: [&str; 3] = ["TEST_REDIS_PORT", "TEST_REDIS_8_PORT", "TEST_VALKEY_9_PORT"];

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
        name: Some(format!("hash field ttl e2e ({port_var})")),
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

/// 字段剩余秒数：-1 没有 TTL，-2 字段不存在。
async fn httl(state: &AppState, id: &str, key: &str, field: &str) -> i64 {
    match cli(state, id, &format!("HTTL {key} FIELDS 1 {field}")).await {
        RedisValue::Array(items) => match items.first() {
            Some(RedisValue::Integer(value)) => *value,
            other => panic!("HTTL returned {other:?}"),
        },
        other => panic!("HTTL returned {other:?}"),
    }
}

/// 字段的到期时刻（unix 秒）。
async fn expire_time(state: &AppState, id: &str, key: &str, field: &str) -> i64 {
    match cli(state, id, &format!("HEXPIRETIME {key} FIELDS 1 {field}")).await {
        RedisValue::Array(items) => match items.first() {
            Some(RedisValue::Integer(value)) => *value,
            other => panic!("HEXPIRETIME returned {other:?}"),
        },
        other => panic!("HEXPIRETIME returned {other:?}"),
    }
}

/// `INFO commandstats` 里有没有这条命令的计数：区分保存走的是 `HSETEX` 还是脚本。
async fn command_was_called(state: &AppState, id: &str, command: &str) -> bool {
    match cli(state, id, "INFO commandstats").await {
        RedisValue::String(info) => info.contains(&format!("cmdstat_{command}:")),
        other => panic!("INFO returned {other:?}"),
    }
}

fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn page(state: &AppState, id: &str, key: &str) -> Vec<HashEntry> {
    let mut entries = Vec::new();
    let mut cursor = "0".to_string();
    loop {
        let page = get_hash_entries(state, id, key, &cursor, None, Some(50))
            .await
            .unwrap_or_else(|err| panic!("the hash page should load: {err:?}"));
        entries.extend(page.entries);
        if page.completed {
            return entries;
        }
        cursor = page.cursor;
    }
}

fn ttl_of(entries: &[HashEntry], field: &str) -> Option<i64> {
    entries
        .iter()
        .find(|entry| entry.field.text.as_deref() == Some(field))
        .unwrap_or_else(|| panic!("field {field} should be on the page"))
        .ttl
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

fn relative(seconds: i64) -> Option<HashFieldInitialTtl> {
    Some(HashFieldInitialTtl {
        mode: HashFieldTtlMode::Relative,
        value: seconds,
    })
}

fn fields(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| b64(name.as_bytes())).collect()
}

/* ── 分页带 TTL ───────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn hash_pages_carry_field_ttls() {
    // gzip 魔数：非 UTF-8 的字段名，HTTL 必须按原始字节发，而不是按展示的十六进制
    const BINARY: &[u8] = &[0x1f, 0x8b, 0x08];
    for port_var in FIELD_TTL_SERVERS {
        let state = AppState::default();
        let opened = open(&state, port_var).await;
        let id = &opened.connection_id;
        let ttl = &opened.capabilities[&CapabilityId::HashFieldTtl];
        assert!(ttl.usable, "{port_var}: {:?}", ttl.reason);

        let key = format!("hashttl:page:{}", uuid::Uuid::new_v4());
        // 字段数超过一页，每一页都要各自带上 TTL
        let mut line = format!("HSET {key}");
        for i in 0..120 {
            line.push_str(&format!(" f{i} v"));
        }
        cli(&state, id, &line).await;
        cli(&state, id, &format!("HEXPIRE {key} 600 FIELDS 2 f1 f99")).await;
        set_hash_field(&state, id, &key, &b64(BINARY), &b64(b"bin"), relative(900))
            .await
            .unwrap_or_else(|err| panic!("{port_var}: seeding a binary field: {err:?}"));

        let entries = page(&state, id, &key).await;
        let binary_ttl = entries
            .iter()
            .find(|entry| entry.field.base64.as_deref() == Some(&b64(BINARY)))
            .expect("the binary field should be on a page")
            .ttl;
        cli(&state, id, &format!("DEL {key}")).await;
        close_connection(&state, id).await.unwrap();

        assert_eq!(entries.len(), 121, "{port_var}");
        for field in ["f1", "f99"] {
            let ttl = ttl_of(&entries, field).unwrap_or_else(|| panic!("{port_var}: {field}"));
            assert!((590..=600).contains(&ttl), "{port_var}: {field} ttl {ttl}");
        }
        assert_eq!(ttl_of(&entries, "f0"), Some(-1), "{port_var}");
        assert_eq!(ttl_of(&entries, "f119"), Some(-1), "{port_var}");
        let binary_ttl = binary_ttl.unwrap_or_else(|| panic!("{port_var}: binary field"));
        assert!(
            (890..=900).contains(&binary_ttl),
            "{port_var}: {binary_ttl}"
        );
    }
}

/// 没有字段 TTL 的服务端：分页照旧，ttl 一律没有；设置类操作被 require 拒绝，什么都不写。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn servers_without_field_ttl_refuse_field_ttl_operations() {
    for port_var in ["TEST_REDIS_LEGACY_PORT", "TEST_DRAGONFLY_PORT"] {
        let state = AppState::default();
        let opened = open(&state, port_var).await;
        let id = &opened.connection_id;
        assert!(
            !opened.capabilities[&CapabilityId::HashFieldTtl].usable,
            "{port_var}"
        );

        let key = format!("hashttl:none:{}", uuid::Uuid::new_v4());
        cli(&state, id, &format!("HSET {key} a 1 b 2")).await;
        if port_var == "TEST_DRAGONFLY_PORT" {
            // Dragonfly 的字段其实可以有 TTL，但整套操作不开放（缺 HPERSIST），分页也不取
            cli(&state, id, &format!("HEXPIRE {key} 600 FIELDS 1 a")).await;
        }
        let entries = page(&state, id, &key).await;
        let set = set_hash_field_ttl(
            &state,
            id,
            &key,
            &fields(&["a"]),
            TtlMode::Relative,
            Some(60),
            None,
        )
        .await;
        let persist = set_hash_field_ttl(
            &state,
            id,
            &key,
            &fields(&["a"]),
            TtlMode::Persist,
            None,
            None,
        )
        .await;
        let created =
            set_hash_field(&state, id, &key, &b64(b"new"), &b64(b"v"), relative(60)).await;
        let new_value = hget(&state, id, &key, "new").await;
        cli(&state, id, &format!("DEL {key}")).await;
        close_connection(&state, id).await.unwrap();

        assert_eq!(entries.len(), 2, "{port_var}");
        assert!(
            entries.iter().all(|entry| entry.ttl.is_none()),
            "{port_var}"
        );
        for result in [set, persist] {
            let payload = result.expect_err("must be refused").payload();
            assert_eq!(payload.code, "redis.capability_unsupported", "{port_var}");
        }
        let payload = created.expect_err("must be refused").payload();
        assert_eq!(payload.code, "redis.capability_unsupported", "{port_var}");
        assert_eq!(new_value, None, "{port_var}: nothing may be written");
    }
}

/// 判据写错时（这里把 Redis 6 的字段 TTL 强行判成可用）：分页照常返回、ttl 为空，
/// 同时降级推送，而不是让打开 key 失败。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn an_httl_rejected_by_the_server_degrades_and_the_page_still_loads() {
    let state = AppState::default();
    let events = recording_sink(&state);
    let opened = open(&state, "TEST_REDIS_LEGACY_PORT").await;
    let id = &opened.connection_id;
    force_capability(
        &state,
        id,
        CapabilityId::HashFieldTtl,
        CapabilityState::Supported,
        true,
    )
    .await;

    let key = format!("hashttl:degrade:{}", uuid::Uuid::new_v4());
    cli(&state, id, &format!("HSET {key} a 1 b 2")).await;
    let entries = page(&state, id, &key).await;
    cli(&state, id, &format!("DEL {key}")).await;
    close_connection(&state, id).await.unwrap();

    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|entry| entry.ttl.is_none()));
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].id, CapabilityId::HashFieldTtl);
    assert_eq!(events[0].capability.state, CapabilityState::Unsupported);
}

/* ── 设置与移除 ───────────────────────────────────────── */

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn field_ttls_are_set_and_removed_with_per_field_outcomes() {
    use HashFieldTtlOutcome::{Applied, ConditionNotMet, Missing, NoTtl};
    for port_var in FIELD_TTL_SERVERS {
        let state = AppState::default();
        let opened = open(&state, port_var).await;
        let id = &opened.connection_id;
        let key = format!("hashttl:set:{}", uuid::Uuid::new_v4());
        cli(&state, id, &format!("HSET {key} a 1 b 2 c 3")).await;
        cli(&state, id, &format!("HEXPIRE {key} 600 FIELDS 1 b")).await;

        // NX：只给还没有 TTL 的；不存在的字段报 missing
        let nx = set_hash_field_ttl(
            &state,
            id,
            &key,
            &fields(&["a", "b", "nope"]),
            TtlMode::Relative,
            Some(300),
            Some(TtlCondition::Nx),
        )
        .await;
        let a_after_nx = httl(&state, id, &key, "a").await;
        let b_after_nx = httl(&state, id, &key, "b").await;

        // GT：只延长。a 300 → 900 生效，b 600 → 450 不生效
        let gt_a = set_hash_field_ttl(
            &state,
            id,
            &key,
            &fields(&["a"]),
            TtlMode::Relative,
            Some(900),
            Some(TtlCondition::Gt),
        )
        .await;
        let gt_b = set_hash_field_ttl(
            &state,
            id,
            &key,
            &fields(&["b"]),
            TtlMode::Relative,
            Some(450),
            Some(TtlCondition::Gt),
        )
        .await;

        // 绝对时刻
        let at = now_unix() + 3600;
        let absolute = set_hash_field_ttl(
            &state,
            id,
            &key,
            &fields(&["c"]),
            TtlMode::Absolute,
            Some(at),
            None,
        )
        .await;
        let c_at = expire_time(&state, id, &key, "c").await;

        // 移除：有 TTL 的 applied，本来就不过期的 noTtl，不存在的 missing
        cli(&state, id, &format!("HSET {key} plain 4")).await;
        let persist = set_hash_field_ttl(
            &state,
            id,
            &key,
            &fields(&["a", "plain", "nope"]),
            TtlMode::Persist,
            None,
            None,
        )
        .await;
        let a_after_persist = httl(&state, id, &key, "a").await;

        let empty =
            set_hash_field_ttl(&state, id, &key, &[], TtlMode::Relative, Some(60), None).await;
        let zero = set_hash_field_ttl(
            &state,
            id,
            &key,
            &fields(&["a"]),
            TtlMode::Relative,
            Some(0),
            None,
        )
        .await;
        let a_survives = hget(&state, id, &key, "a").await;
        cli(&state, id, &format!("DEL {key}")).await;
        close_connection(&state, id).await.unwrap();

        assert_eq!(
            nx.unwrap_or_else(|err| panic!("{port_var}: {err:?}")),
            [Applied, ConditionNotMet, Missing],
            "{port_var}"
        );
        assert!(
            (290..=300).contains(&a_after_nx),
            "{port_var}: {a_after_nx}"
        );
        assert!(
            (590..=600).contains(&b_after_nx),
            "{port_var}: {b_after_nx}"
        );
        assert_eq!(gt_a.unwrap(), [Applied], "{port_var}");
        assert_eq!(gt_b.unwrap(), [ConditionNotMet], "{port_var}");
        assert_eq!(absolute.unwrap(), [Applied], "{port_var}");
        assert_eq!(c_at, at, "{port_var}");
        assert_eq!(persist.unwrap(), [Applied, NoTtl, Missing], "{port_var}");
        assert_eq!(a_after_persist, -1, "{port_var}");
        assert!(empty.unwrap().is_empty(), "{port_var}");
        assert!(
            matches!(
                zero.as_ref().map_err(AppError::code),
                Err(ErrorCode::TtlRelativeTooShort)
            ),
            "{port_var}: a zero TTL deletes the field and must be refused: {zero:?}"
        );
        assert_eq!(a_survives.as_deref(), Some("1"), "{port_var}");
    }
}

/// 一次超过一块（1000 个字段）：分块发出，结局按请求顺序拼回来。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn many_fields_are_sent_in_chunks_and_outcomes_keep_their_order() {
    let state = AppState::default();
    let opened = open(&state, "TEST_REDIS_PORT").await;
    let id = &opened.connection_id;
    let key = format!("hashttl:chunks:{}", uuid::Uuid::new_v4());
    let mut line = format!("HSET {key}");
    for i in 0..1500 {
        line.push_str(&format!(" f{i} v"));
    }
    cli(&state, id, &line).await;
    cli(&state, id, &format!("HEXPIRE {key} 600 FIELDS 1 f1200")).await;

    let mut names: Vec<String> = (0..1500).map(|i| format!("f{i}")).collect();
    names.push("nope".into());
    let request: Vec<String> = names.iter().map(|name| b64(name.as_bytes())).collect();
    let outcomes = set_hash_field_ttl(
        &state,
        id,
        &key,
        &request,
        TtlMode::Relative,
        Some(300),
        Some(TtlCondition::Nx),
    )
    .await;
    let last = httl(&state, id, &key, "f1499").await;
    cli(&state, id, &format!("DEL {key}")).await;
    close_connection(&state, id).await.unwrap();

    let outcomes = outcomes.unwrap();
    assert_eq!(outcomes.len(), 1501);
    assert_eq!(outcomes[1200], HashFieldTtlOutcome::ConditionNotMet);
    assert_eq!(outcomes[1500], HashFieldTtlOutcome::Missing);
    let applied = outcomes
        .iter()
        .filter(|outcome| **outcome == HashFieldTtlOutcome::Applied)
        .count();
    assert_eq!(applied, 1499);
    assert!((290..=300).contains(&last), "{last}");
}

/* ── 新增字段带过期时间 ───────────────────────────────── */

/// 写值并以给定的过期时间覆盖原有的：新字段带上 TTL，已有字段的 TTL 被替换。
async fn assert_new_field_gets_its_ttl(state: &AppState, id: &str, label: &str) {
    let key = format!("hashttl:new:{}", uuid::Uuid::new_v4());
    cli(state, id, &format!("HSET {key} old 1")).await;
    cli(state, id, &format!("HEXPIRE {key} 600 FIELDS 1 old")).await;

    let created = set_hash_field(state, id, &key, &b64(b"new"), &b64(b"v"), relative(120)).await;
    let new_value = hget(state, id, &key, "new").await;
    let new_ttl = httl(state, id, &key, "new").await;

    let at = now_unix() + 7200;
    let replaced = set_hash_field(
        state,
        id,
        &key,
        &b64(b"old"),
        &b64(b"2"),
        Some(HashFieldInitialTtl {
            mode: HashFieldTtlMode::Absolute,
            value: at,
        }),
    )
    .await;
    let old_value = hget(state, id, &key, "old").await;
    let old_at = expire_time(state, id, &key, "old").await;

    let past = set_hash_field(
        state,
        id,
        &key,
        &b64(b"gone"),
        &b64(b"v"),
        Some(HashFieldInitialTtl {
            mode: HashFieldTtlMode::Absolute,
            value: now_unix() - 10,
        }),
    )
    .await;
    let gone = hget(state, id, &key, "gone").await;
    cli(state, id, &format!("DEL {key}")).await;

    created.unwrap_or_else(|err| panic!("{label}: {err:?}"));
    assert_eq!(new_value.as_deref(), Some("v"), "{label}");
    assert!((110..=120).contains(&new_ttl), "{label}: {new_ttl}");
    replaced.unwrap_or_else(|err| panic!("{label}: {err:?}"));
    assert_eq!(old_value.as_deref(), Some("2"), "{label}");
    assert_eq!(old_at, at, "{label}: the given expiry replaces the old one");
    assert!(
        matches!(
            past.as_ref().map_err(AppError::code),
            Err(ErrorCode::TtlAbsoluteInPast)
        ),
        "{label}: {past:?}"
    );
    assert_eq!(gone, None, "{label}");
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn a_new_field_with_ttl_goes_through_hsetex_or_the_script() {
    // (端口, 强行关掉 HSETEX, 应走的命令)
    let cases = [
        ("TEST_REDIS_PORT", false, "eval"),
        ("TEST_REDIS_8_PORT", false, "hsetex"),
        ("TEST_VALKEY_9_PORT", false, "hsetex"),
        // Valkey 上的脚本路径（redis.acl_check_cmd 在 Valkey 里也要可用）
        ("TEST_VALKEY_9_PORT", true, "eval"),
    ];
    for (port_var, disable_set_ex, expected) in cases {
        let label = format!("{port_var} (HSETEX disabled: {disable_set_ex})");
        let state = AppState::default();
        let opened = open(&state, port_var).await;
        let id = &opened.connection_id;
        if disable_set_ex {
            force_capability(
                &state,
                id,
                CapabilityId::HashSetEx,
                CapabilityState::Unsupported,
                false,
            )
            .await;
        }
        cli(&state, id, "CONFIG RESETSTAT").await;
        assert_new_field_gets_its_ttl(&state, id, &label).await;
        let used_hsetex = command_was_called(&state, id, "hsetex").await;
        let used_eval = command_was_called(&state, id, "eval").await;
        close_connection(&state, id).await.unwrap();

        assert_eq!(used_hsetex, expected == "hsetex", "{label}");
        assert_eq!(used_eval, expected == "eval", "{label}");
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn a_new_field_with_ttl_is_refused_without_hsetex_or_scripting() {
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
    let key = format!("hashttl:refuse:{}", uuid::Uuid::new_v4());
    let created = set_hash_field(&state, id, &key, &b64(b"new"), &b64(b"v"), relative(60)).await;
    let value = hget(&state, id, &key, "new").await;
    close_connection(&state, id).await.unwrap();

    // 两种写法都走不通：拒绝，cause 说 Lua 脚本为什么不可用
    let payload = created.expect_err("must be refused").payload();
    assert_eq!(payload.code, "redis.hash_ttl_write_unavailable");
    assert_eq!(
        payload.cause.map(|cause| cause.code).as_deref(),
        Some("redis.capability_unsupported")
    );
    assert_eq!(
        value, None,
        "never a plain HSET that leaves a permanent field"
    );
}

/* ── 权限 ─────────────────────────────────────────────── */

async fn with_acl_user<T>(
    rules: &str,
    seed: &str,
    run: impl AsyncFnOnce(&AppState, &str, &str) -> T,
) -> (T, Vec<(String, Option<String>, i64)>) {
    let user = "hashttl-acl";
    let admin_state = AppState::default();
    let admin = open(&admin_state, "TEST_REDIS_PORT").await;
    let admin_id = &admin.connection_id;
    cli(
        &admin_state,
        admin_id,
        &format!("ACL SETUSER {user} reset on >pw ~* &* +@all {rules}"),
    )
    .await;
    let key = format!("hashttl:acl:{}", uuid::Uuid::new_v4());
    cli(&admin_state, admin_id, &format!("HSET {key} {seed}")).await;
    cli(
        &admin_state,
        admin_id,
        &format!("HEXPIRE {key} 600 FIELDS 1 a"),
    )
    .await;

    let state = AppState::default();
    let mut config = config("TEST_REDIS_PORT");
    config.username = Some(user.into());
    config.auth = Some("pw".into());
    let opened = open_connection(&state, config)
        .await
        .expect("ACL user should connect");
    let outcome = run(&state, &opened.connection_id, &key).await;

    let mut fields = Vec::new();
    for field in ["a", "b", "new"] {
        let value = hget(&admin_state, admin_id, &key, field).await;
        let ttl = httl(&admin_state, admin_id, &key, field).await;
        fields.push((field.to_string(), value, ttl));
    }
    cli(&admin_state, admin_id, &format!("DEL {key}")).await;
    cli(&admin_state, admin_id, &format!("ACL DELUSER {user}")).await;
    close_connection(&admin_state, admin_id).await.unwrap();
    (outcome, fields)
}

/// ACL 禁了 HTTL 的用户：分页照常返回、ttl 为空；这是权限不是能力，不降级。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn a_denied_httl_leaves_the_page_without_ttls() {
    let ((entries, after), _) = with_acl_user("-httl", "a 1 b 2", async |state, id, key| {
        let entries = page(state, id, key).await;
        let after = {
            let sessions = state.sessions.lock().await;
            sessions
                .get(id)
                .unwrap()
                .runtime
                .capability(CapabilityId::HashFieldTtl)
        };
        (entries, after)
    })
    .await;

    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|entry| entry.ttl.is_none()));
    assert_eq!(
        after.state,
        CapabilityState::Supported,
        "{:?}",
        after.reason
    );
}

/// ACL 禁了 HEXPIRE 的用户：设置报权限错误并点名 `HEXPIRE`；新增字段走脚本时，
/// 脚本在 HSET 之前就查出权限不够，什么都不写 —— 不能留下一个永久字段。
#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn a_denied_hexpire_is_a_permission_error_and_writes_nothing() {
    let ((set, created), fields) =
        with_acl_user("-hexpire -hexpireat", "a 1 b 2", async |state, id, key| {
            let set = set_hash_field_ttl(
                state,
                id,
                key,
                &fields(&["b"]),
                TtlMode::Relative,
                Some(60),
                None,
            )
            .await;
            let created =
                set_hash_field(state, id, key, &b64(b"new"), &b64(b"v"), relative(60)).await;
            (set, created)
        })
        .await;

    for result in [set.map(|_| ()), created] {
        let error = result.expect_err("HEXPIRE is denied");
        assert!(
            matches!(&error, AppError::PermissionDenied { command: Some(command), .. } if command == "HEXPIRE"),
            "{error:?}"
        );
    }
    let field = |name: &str| fields.iter().find(|(field, ..)| field == name).unwrap();
    assert_eq!(field("b").2, -1, "b must stay without a TTL");
    assert_eq!(field("new").1, None, "the new field must not be written");
}

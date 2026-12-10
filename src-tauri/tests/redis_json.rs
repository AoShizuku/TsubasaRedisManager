//! JSON 的端到端测试。默认忽略，由 scripts/dev/e2e.ps1 运行。
//!
//! JSON 有四家实现：Redis 8 自带的 RedisJSON、Redis Stack 7.2 的 RedisJSON 2.6、valkey-bundle 的
//! valkey-json、Dragonfly 内建。它们的 `TYPE` 都回 `ReJSON-RL`，但回复的形状（bulk 还是 simple
//! string、类型不符时是 `[nil]` 还是报错）各不相同，只有真服务端说得准。这里每条用例都在四家上各跑一遍，
//! 用 `open_servers` 打开矩阵；某一家的行为与别家不同时按 `Flavor` 分支断言，不跳过。
//!
//! 现在覆盖类型识别与元信息头，见 doc/backend/ipc-contract.md「类型识别」。

use std::fmt::Write as _;

use serial_test::serial;
use tsubasa_redis_manager_lib::error::AppError;
use tsubasa_redis_manager_lib::models::{ConnectionConfig, JsonKind, RedisValue};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, get_key_meta, open_connection, scan_keys,
};
use tsubasa_redis_manager_lib::services::task::scan_and_annotate_one_page;
use tsubasa_redis_manager_lib::services::values::{clone_key, delete_keys, KeyExpiry};
use tsubasa_redis_manager_lib::state::AppState;

/// 四家 JSON 实现。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flavor {
    /// `redis:8-alpine`，自带全部模块
    Redis8,
    /// `redis/redis-stack-server:7.2.0-v18`，RedisJSON 2.6
    Stack72,
    /// `valkey/valkey-bundle`，valkey-json
    ValkeyBundle,
    /// Dragonfly 内建的 JSON
    Dragonfly,
}

impl Flavor {
    const ALL: [Flavor; 4] = [
        Flavor::Redis8,
        Flavor::Stack72,
        Flavor::ValkeyBundle,
        Flavor::Dragonfly,
    ];

    /// e2e.ps1 设的端口环境变量
    fn port_var(self) -> &'static str {
        match self {
            Flavor::Redis8 => "TEST_REDIS_8_PORT",
            Flavor::Stack72 => "TEST_REDIS_STACK_PORT",
            Flavor::ValkeyBundle => "TEST_VALKEY_BUNDLE_PORT",
            Flavor::Dragonfly => "TEST_DRAGONFLY_PORT",
        }
    }
}

/// 矩阵里一家服务端上开好的一个会话。
struct Server {
    flavor: Flavor,
    state: AppState,
    id: String,
}

impl Server {
    async fn open(flavor: Flavor, readonly: bool) -> Self {
        let port_var = flavor.port_var();
        let port = std::env::var(port_var)
            .unwrap_or_else(|_| panic!("{port_var} is required (run scripts/dev/e2e.ps1)"))
            .parse()
            .unwrap();
        let config = ConnectionConfig {
            host: std::env::var("TEST_REDIS_HOST").expect("TEST_REDIS_HOST is required"),
            port,
            auth: None,
            username: None,
            db: None,
            name: Some(format!("json e2e ({flavor:?})")),
            separator: None,
            connection_read_only: Some(readonly),
            cluster: None,
            ssl_options: None,
            ssh_options: None,
            sentinel_options: None,
        };
        let state = AppState::default();
        let opened = open_connection(&state, config)
            .await
            .unwrap_or_else(|err| panic!("{flavor:?} should open: {err:?}"));
        Server {
            flavor,
            state,
            id: opened.connection_id,
        }
    }

    async fn cli(&self, line: &str) -> Result<RedisValue, String> {
        execute_cli(&self.state, &self.id, line)
            .await
            .map(|result| result.value)
            .map_err(|err| format!("{line}: {err:?}"))
    }

    async fn close(self) {
        close_connection(&self.state, &self.id)
            .await
            .expect("connection should close");
    }
}

/// 四家依次打开可写会话。缺端口环境变量直接失败：跑 e2e.ps1。
async fn open_servers() -> Vec<Server> {
    let mut servers = Vec::new();
    for flavor in Flavor::ALL {
        servers.push(Server::open(flavor, false).await);
    }
    servers
}

/// 每家的失败攒起来一起报：一家挂了不该挡住看其余三家。
fn report(failures: Vec<String>) {
    if !failures.is_empty() {
        let mut message = String::new();
        for failure in failures {
            let _ = writeln!(message, "{failure}");
        }
        panic!("{message}");
    }
}

/// 元信息头的样本：(key 后缀, 根的 JSON 文本, 根的种类, 大小)。
fn roots() -> Vec<(&'static str, String, JsonKind, Option<u64>)> {
    vec![
        (
            "object",
            r#"{"a":1,"b":[1,2],"c":"x"}"#.into(),
            JsonKind::Object,
            Some(3),
        ),
        ("array", "[1,2,3,4]".into(), JsonKind::Array, Some(4)),
        // 字节数而不是字符数：两个汉字各 3 字节
        (
            "string",
            "\"\u{4e2d}\u{6587}ab\"".into(),
            JsonKind::String,
            Some(8),
        ),
        // integer 与 number 归并：界面不区分
        ("integer", "42".into(), JsonKind::Number, None),
        ("float", "1.5".into(), JsonKind::Number, None),
        ("boolean", "true".into(), JsonKind::Boolean, None),
        ("null", "null".into(), JsonKind::Null, None),
    ]
}

/// 写入全部样本，对象根另设 TTL。返回 (key, 种类, 大小) 列表。
async fn seed_roots(
    server: &Server,
    prefix: &str,
) -> Result<Vec<(String, JsonKind, Option<u64>)>, String> {
    let mut keys = Vec::new();
    for (suffix, json, kind, size) in roots() {
        let key = format!("{prefix}{suffix}");
        server.cli(&format!("JSON.SET {key} $ '{json}'")).await?;
        keys.push((key, kind, size));
    }
    server.cli(&format!("EXPIRE {prefix}object 600")).await?;
    Ok(keys)
}

async fn meta_and_scans(server: &Server, prefix: &str) -> Result<(), String> {
    let keys = seed_roots(server, prefix).await?;

    // 元信息头：类型归一、根的种类、按根取的大小、不发 OBJECT ENCODING、MEMORY 照发、TTL 照常
    for (key, kind, size) in &keys {
        let meta = get_key_meta(&server.state, &server.id, key)
            .await
            .map_err(|err| format!("meta of {key}: {err:?}"))?;
        if meta.key_type.as_deref() != Some("json") {
            return Err(format!("{key}: keyType {:?}", meta.key_type));
        }
        if meta.json.as_ref().map(|json| json.root) != Some(*kind) {
            return Err(format!("{key}: json {:?}, expected {kind:?}", meta.json));
        }
        if meta.size != *size {
            return Err(format!("{key}: size {:?}, expected {size:?}", meta.size));
        }
        if meta.encoding.is_some() {
            return Err(format!("{key}: encoding {:?}", meta.encoding));
        }
        if meta.memory.is_none() {
            return Err(format!("{key}: MEMORY USAGE should still be read"));
        }
        let ttl_ok = if key.ends_with("object") {
            (590..=600).contains(&meta.ttl)
        } else {
            meta.ttl == -1
        };
        if !ttl_ok {
            return Err(format!("{key}: ttl {}", meta.ttl));
        }
    }

    // 侧栏扫描（redis_scan_keys）
    let pattern = format!("{prefix}*");
    let mut scanned = Vec::new();
    let mut cursor = "0".to_string();
    loop {
        let page = scan_keys(
            &server.state,
            &server.id,
            &cursor,
            Some(pattern.clone()),
            Some(500),
            true,
        )
        .await
        .map_err(|err| format!("scan: {err:?}"))?;
        scanned.extend(page.keys);
        if page.completed {
            break;
        }
        cursor = page.cursor;
    }
    if scanned.len() != keys.len() {
        return Err(format!("scan listed {} keys", scanned.len()));
    }
    for entry in &scanned {
        if entry.key_type.as_deref() != Some("json") {
            return Err(format!(
                "scan: {:?} has keyType {:?}",
                entry.key, entry.key_type
            ));
        }
    }

    // 扫描任务的页循环（事件项的 keyType 来自同一个 annotate_keys）
    let runtime = {
        let sessions = server.state.sessions.lock().await;
        sessions.get(&server.id).expect("session").runtime.clone()
    };
    let mut executor = runtime.executor.lock().await;
    let mut annotated = Vec::new();
    let mut cursor = "0".to_string();
    loop {
        let (next, entries) =
            scan_and_annotate_one_page(&mut executor, &cursor, Some(&pattern), 500, false)
                .await
                .map_err(|err| format!("task scan: {err:?}"))?;
        annotated.extend(entries);
        if next == "0" {
            break;
        }
        cursor = next;
    }
    drop(executor);
    if annotated.len() != keys.len()
        || annotated
            .iter()
            .any(|entry| entry.key_type.as_deref() != Some("json"))
    {
        let types: Vec<_> = annotated.iter().map(|entry| &entry.key_type).collect();
        return Err(format!("task scan: {types:?}"));
    }

    // 克隆快照回的类型（脚本里的 TYPE 原文）同样归一
    let copy = format!("{prefix}copy");
    let cloned = clone_key(
        &server.state,
        &server.id,
        &server.id,
        format!("{prefix}object"),
        &copy,
        KeyExpiry::Persist,
    )
    .await
    .map_err(|err| format!("clone: {err:?}"))?;
    if cloned.key_type != "json" {
        return Err(format!("clone reported keyType {}", cloned.key_type));
    }
    Ok(())
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn json_keys_are_identified_with_their_root_kind_and_size() {
    let mut failures = Vec::new();
    for server in open_servers().await {
        let prefix = format!("json:e2e:meta:{}:", uuid::Uuid::new_v4());
        let result = meta_and_scans(&server, &prefix).await;

        let mut doomed: Vec<String> = roots()
            .into_iter()
            .map(|(suffix, ..)| format!("{prefix}{suffix}"))
            .collect();
        doomed.push(format!("{prefix}copy"));
        let cleanup = delete_keys(&server.state, &server.id, &doomed).await;
        let flavor = server.flavor;
        server.close().await;
        if let Err(err) = result {
            failures.push(format!("{flavor:?}: {err}"));
        }
        if let Err(err) = cleanup {
            failures.push(format!("{flavor:?}: cleanup failed: {err:?}"));
        }
    }
    report(failures);
}

/// 只读会话的 CLI：JSON 读命令放行，写命令照旧拦下。
/// `JSON.DEBUG` 也拦：valkey-json 的子命令里有 admin 的 `KEYTABLE-CORRUPT`。
async fn readonly_cli(writer: &Server, reader: &Server, key: &str) -> Result<(), String> {
    writer
        .cli(&format!(r#"JSON.SET {key} $ '{{"a":[1,2]}}'"#))
        .await?;
    for line in [
        format!("JSON.GET {key} $"),
        format!("json.type {key} $.a"),
        format!("JSON.ARRLEN {key} $.a"),
        format!("JSON.OBJKEYS {key} $"),
    ] {
        reader.cli(&line).await?;
    }
    for line in [
        format!("JSON.SET {key} $.a 1"),
        format!("json.del {key} $.a"),
        format!("JSON.DEBUG MEMORY {key}"),
    ] {
        match execute_cli(&reader.state, &reader.id, &line).await {
            Err(AppError::ReadonlyWriteRejected(_)) => {}
            other => return Err(format!("{line} should be rejected, got {other:?}")),
        }
    }
    // 拦下的写没有到达服务端
    match writer.cli(&format!("JSON.ARRLEN {key} $.a")).await? {
        RedisValue::Array(items) if matches!(items.as_slice(), [RedisValue::Integer(2)]) => Ok(()),
        other => Err(format!("the array should be untouched, got {other:?}")),
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn readonly_sessions_pass_json_reads_and_block_writes_in_the_cli() {
    let mut failures = Vec::new();
    for flavor in Flavor::ALL {
        let writer = Server::open(flavor, false).await;
        let reader = Server::open(flavor, true).await;
        let key = format!("json:e2e:readonly:{}", uuid::Uuid::new_v4());
        let result = readonly_cli(&writer, &reader, &key).await;
        let cleanup = delete_keys(&writer.state, &writer.id, &[&key]).await;
        reader.close().await;
        writer.close().await;
        if let Err(err) = result {
            failures.push(format!("{flavor:?}: {err}"));
        }
        if let Err(err) = cleanup {
            failures.push(format!("{flavor:?}: cleanup failed: {err:?}"));
        }
    }
    report(failures);
}

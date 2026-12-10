//! JSON 的端到端测试。默认忽略，由 scripts/dev/e2e.ps1 运行。
//!
//! JSON 有四家实现：Redis 8 自带的 RedisJSON、Redis Stack 7.2 的 RedisJSON 2.6、valkey-bundle 的
//! valkey-json、Dragonfly 内建。它们的 `TYPE` 都回 `ReJSON-RL`，但回复的形状（bulk 还是 simple
//! string、类型不符时是 `[nil]` 还是报错）各不相同，只有真服务端说得准。这里每条用例都在四家上各跑一遍，
//! 用 `open_servers` 打开矩阵；某一家的行为与别家不同时按 `Flavor` 分支断言，不跳过。
//!
//! 覆盖类型识别与元信息头（doc/backend/ipc-contract.md「类型识别」）与只读的树（doc/backend/json.md）。

use std::collections::BTreeSet;
use std::fmt::Write as _;

use base64::{engine::general_purpose, Engine as _};
use serial_test::serial;
use tsubasa_redis_manager_lib::error::AppError;
use tsubasa_redis_manager_lib::models::{ConnectionConfig, JsonKind, RedisText, RedisValue};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, get_key_meta, open_connection, scan_keys,
};
use tsubasa_redis_manager_lib::services::json::{
    get_array_window, get_node, get_object_keys, get_object_window, JsonArrayWindow, JsonEntry,
    JsonObjectKeys, JsonSegment, JsonValue,
};
use tsubasa_redis_manager_lib::services::task::scan_and_annotate_one_page;
use tsubasa_redis_manager_lib::services::values::{
    clone_key, delete_keys, get_full_value, KeyExpiry, ValueRef,
};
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
        Self::try_open(flavor, None, readonly)
            .await
            .unwrap_or_else(|err| panic!("{flavor:?} should open: {err}"))
    }

    /// `user` 是 (用户名, 密码)。
    async fn try_open(
        flavor: Flavor,
        user: Option<(&str, &str)>,
        readonly: bool,
    ) -> Result<Self, String> {
        let port_var = flavor.port_var();
        let port = std::env::var(port_var)
            .unwrap_or_else(|_| panic!("{port_var} is required (run scripts/dev/e2e.ps1)"))
            .parse()
            .unwrap();
        let config = ConnectionConfig {
            host: std::env::var("TEST_REDIS_HOST").expect("TEST_REDIS_HOST is required"),
            port,
            auth: user.map(|(_, password)| password.to_string()),
            username: user.map(|(name, _)| name.to_string()),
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
            .map_err(|err| format!("{err:?}"))?;
        Ok(Server {
            flavor,
            state,
            id: opened.connection_id,
        })
    }

    async fn cli(&self, line: &str) -> Result<RedisValue, String> {
        execute_cli(&self.state, &self.id, line)
            .await
            .map(|result| result.value)
            .map_err(|err| format!("{line}: {err:?}"))
    }

    /// 按字节发一条命令，绕过 CLI 的分词与只读判定（名字里有引号、控制字符、非 UTF-8 字节）。
    async fn raw(&self, command: redis::Cmd) -> Result<redis::Value, String> {
        let runtime = {
            let sessions = self.state.sessions.lock().await;
            sessions.get(&self.id).expect("session").runtime.clone()
        };
        let mut executor = runtime.executor.lock().await;
        executor
            .query_raw(command)
            .await
            .map_err(|err| format!("{err:?}"))
    }

    async fn json_set(&self, key: &str, path: &[u8], json: &[u8]) -> Result<(), String> {
        let mut command = redis::cmd("JSON.SET");
        command.arg(key).arg(path).arg(json);
        match self.raw(command).await? {
            redis::Value::Okay => Ok(()),
            other => Err(format!("JSON.SET {key}: {other:?}")),
        }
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

/* ── 只读的树（doc/backend/json.md）──────────────────── */

fn name(bytes: impl AsRef<[u8]>) -> JsonSegment {
    JsonSegment::Name {
        name: general_purpose::STANDARD.encode(bytes),
    }
}

fn index(index: u64) -> JsonSegment {
    JsonSegment::Index { index }
}

fn b64(bytes: impl AsRef<[u8]>) -> String {
    general_purpose::STANDARD.encode(bytes)
}

fn code_of(err: &AppError) -> String {
    err.payload().code
}

fn ok(value: JsonValue) -> JsonEntry {
    JsonEntry::Ok { value }
}

fn number(literal: &str) -> JsonValue {
    JsonValue::Number {
        literal: literal.into(),
    }
}

fn string(text: &str) -> JsonValue {
    JsonValue::String {
        bytes: text.len() as u64,
        value: Some(RedisText {
            text: Some(text.into()),
            base64: None,
            total_bytes: None,
        }),
    }
}

/// 期望某个 code 的错误。
fn expect_code<T: std::fmt::Debug>(
    what: &str,
    result: Result<T, AppError>,
    code: &str,
) -> Result<(), String> {
    match result {
        Err(err) if code_of(&err) == code => Ok(()),
        other => Err(format!("{what}: expected {code}, got {other:?}")),
    }
}

/// 名字首尾是空白：后端不拿它拼路径（`json::trimmed_by_parsers`）。
fn edge_whitespace(name: &str) -> bool {
    name.starts_with(char::is_whitespace) || name.ends_with(char::is_whitespace)
}

/// 字段名字符矩阵：(名字, 值的 JSON 文本, 读到时应有的值)。
///
/// 值都不相同，读到了别的字段就看得出来。首尾空白的名字都配了一个修剪后的同名字段：
/// RedisJSON 修剪开头的空格、Dragonfly 修剪首尾的空白，按修剪后的名字去找，读到的是那个同名字段。
fn name_matrix() -> Vec<(String, String, JsonValue)> {
    let names = [
        "plain",
        "sp ace",
        "tab\t",
        "nl\n",
        "dq\"",
        "sq'",
        "bs\\",
        "br[]",
        ",",
        ":",
        "$",
        "*",
        "@type",
        "/",
        "(",
        ")",
        "?",
        "",
        "123",
        "中文",
        "😀",
        "nul\0",
        "del\x7f",
        "a.b",
        "a-b",
        "a.b@c",
        "$ref",
        "a'b\\c",
        " lead",
        "lead",
        "trail ",
        "trail",
        "\ttab",
        "tab",
        "nl2\n",
        "nl2",
        "\u{a0}nb",
        "nb",
        "\u{3000}cjk",
        "cjk",
        // 零宽与格式字符：不是空白，四家都不修剪（Dragonfly 以错误拒绝）
        "\u{feff}bom",
        "bom\u{feff}",
        "bom",
        "\u{200b}zw",
        "zw\u{200b}",
        "zw",
        "\u{180e}mvs",
        "mvs\u{180e}",
        "mvs",
        "\u{2060}wj",
        "wj\u{2060}",
        "wj",
        // 是空白、但 Dragonfly 拒绝而不是修剪的：判据照样挡住
        "\u{85}nel",
        "nel",
        "ls\u{2028}",
        "ls",
    ];
    let mut matrix: Vec<(String, String, JsonValue)> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.to_string(), i.to_string(), number(&i.to_string())))
        .collect();
    // Stack 7.2：名字带 ' 时长度命令回 []，字符串与容器读不出大小
    for (name, json, value) in [
        ("sq-str'", "\"text\"", string("text")),
        ("sq-obj'", "{\"a\":1}", JsonValue::Object { len: 1 }),
        ("plain-str", "\"text\"", string("text")),
        ("plain-obj", "{\"a\":1}", JsonValue::Object { len: 1 }),
    ] {
        matrix.push((name.into(), json.into(), value));
    }
    matrix
}

/// 这一家上这个名字必须可读（`Some(true)`）、必须是 unaddressable（`Some(false)`），还是两可（`None`）。
/// 两可之外的约束只有一条：绝不读到别的值。
fn must_read(flavor: Flavor, name: &str, value: &JsonValue) -> Option<bool> {
    if edge_whitespace(name) {
        return Some(false);
    }
    match flavor {
        Flavor::Redis8 => Some(true),
        Flavor::Stack72 => {
            Some(!(name.contains('\'') && !matches!(value, JsonValue::Number { .. })))
        }
        // 含 NUL、以反斜杠结尾的名字被拒；反斜杠在中间可以
        Flavor::ValkeyBundle => Some(!(name.contains('\0') || name.ends_with('\\'))),
        Flavor::Dragonfly => match name {
            "plain" | "123" | "中文" | "a.b" | "a-b" | "lead" | "trail" | "tab" | "nl2" | "nb"
            | "cjk" | "plain-str" | "plain-obj" | "bom" | "zw" | "mvs" | "wj" | "nel" | "ls" => {
                Some(true)
            }
            "@type" | "$ref" | "sp ace" | "a.b@c" | "" | "😀" | "nul\0" | "\u{feff}bom"
            | "bom\u{feff}" | "\u{200b}zw" | "zw\u{200b}" | "\u{180e}mvs" | "mvs\u{180e}"
            | "\u{2060}wj" | "wj\u{2060}" => Some(false),
            _ => None,
        },
    }
}

async fn field_name_matrix(server: &Server, key: &str) -> Result<(), String> {
    let matrix = name_matrix();
    let mut doc = String::from("{");
    for (i, (name, json, _)) in matrix.iter().enumerate() {
        if i > 0 {
            doc.push(',');
        }
        doc.push_str(&serde_json::to_string(name).unwrap());
        doc.push(':');
        doc.push_str(json);
    }
    doc.push('}');
    server.json_set(key, b"$", doc.as_bytes()).await?;
    let (state, id) = (&server.state, server.id.as_str());

    // 名单完整（Dragonfly 按字典序，比较集合）
    let listed = match get_object_keys(state, id, key, &[], false).await {
        Ok(JsonObjectKeys::Listed { names, .. }) => names,
        other => return Err(format!("object keys: {other:?}")),
    };
    let listed: BTreeSet<String> = listed
        .into_iter()
        .map(|name| name.text.expect("UTF-8 names"))
        .collect();
    let expected: BTreeSet<String> = matrix.iter().map(|(name, ..)| name.clone()).collect();
    if listed != expected {
        return Err(format!("listed names differ: {listed:?}"));
    }

    let names: Vec<String> = matrix.iter().map(|(name, ..)| b64(name)).collect();
    let entries = get_object_window(state, id, key, &[], &names)
        .await
        .map_err(|err| format!("window: {err:?}"))?;
    let mut failures = Vec::new();
    for ((field, _, value), entry) in matrix.iter().zip(&entries) {
        let read = if *entry == ok(value.clone()) {
            true
        } else if *entry == JsonEntry::Unaddressable {
            false
        } else {
            failures.push(format!("{field:?} silently read as {entry:?}"));
            continue;
        };
        if let Some(expected) = must_read(server.flavor, field, value) {
            if read != expected {
                failures.push(format!("{field:?}: readable {read}, expected {expected}"));
            }
        }
        // 单个节点与窗口同一个结论；目标本身被拒是错误而不是一格
        match get_node(state, id, key, &[name(field)]).await {
            Ok(node) if read && node == *entry => {}
            Err(err) if !read && code_of(&err) == "redis.json_path_unaddressable" => {}
            other => failures.push(format!("{field:?}: node {other:?}, window {entry:?}")),
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n  "))
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn field_names_are_read_correctly_or_reported_unaddressable() {
    let mut failures = Vec::new();
    for server in open_servers().await {
        let key = format!("json:e2e:names:{}", uuid::Uuid::new_v4());
        let result = field_name_matrix(&server, &key).await;
        let cleanup = delete_keys(&server.state, &server.id, &[&key]).await;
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

/// 服务端自己的 `JSON.GET key P` 原文，剥掉「每个匹配一项」的外层数组。
async fn server_literal(server: &Server, key: &str, path: &str) -> Result<String, String> {
    let mut command = redis::cmd("JSON.GET");
    command.arg(key).arg(path);
    match server.raw(command).await? {
        redis::Value::BulkString(bytes) => {
            let text = String::from_utf8(bytes).map_err(|err| err.to_string())?;
            text.strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
                .map(str::to_string)
                .ok_or_else(|| format!("GET {path}: {text}"))
        }
        other => Err(format!("GET {path}: {other:?}")),
    }
}

async fn number_literals(server: &Server, key: &str) -> Result<(), String> {
    let doc = r#"{"big":123456789012345678901234567890,"neg":-123456789012345678901234567890,"u64":18446744073709551615,"one":1.0,"nz":-0.0,"exp":1E5,"arr":[123456789012345678901234567890,1.0,-0.0,1E5]}"#;
    server.json_set(key, b"$", doc.as_bytes()).await?;
    let (state, id) = (&server.state, server.id.as_str());

    for field in ["big", "neg", "u64", "one", "nz", "exp"] {
        let literal = server_literal(server, key, &format!("$['{field}']")).await?;
        let node = get_node(state, id, key, &[name(field)])
            .await
            .map_err(|err| format!("{field}: {err:?}"))?;
        if node != ok(number(&literal)) {
            return Err(format!("{field}: {node:?}, server says {literal}"));
        }
    }
    // Dragonfly 把超出 i64 的整数报成 string：仍然读成数字，不是过期
    if server.flavor == Flavor::Dragonfly {
        let reply = server.cli(&format!("JSON.TYPE {key} $.big")).await?;
        let reported_string = matches!(
            &reply,
            RedisValue::Array(items)
                if matches!(items.as_slice(), [RedisValue::String(kind)] if kind == "string")
        );
        if !reported_string {
            return Err(format!("Dragonfly JSON.TYPE of a big integer: {reply:?}"));
        }
    }

    let array = server_literal(server, key, "$['arr']").await?;
    let literals: Vec<&str> = array
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .ok_or_else(|| format!("arr: {array}"))?
        .split(',')
        .collect();
    let window = get_array_window(state, id, key, &[name("arr")], 0, 10)
        .await
        .map_err(|err| format!("arr window: {err:?}"))?;
    let expected = JsonArrayWindow {
        len: 4,
        entries: literals.iter().map(|literal| ok(number(literal))).collect(),
    };
    if window != expected {
        return Err(format!("arr window {window:?}, server says {array}"));
    }
    Ok(())
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn number_literals_are_read_verbatim() {
    let mut failures = Vec::new();
    for server in open_servers().await {
        let key = format!("json:e2e:numbers:{}", uuid::Uuid::new_v4());
        let result = number_literals(&server, &key).await;
        let cleanup = delete_keys(&server.state, &server.id, &[&key]).await;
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

fn wide_doc(fields: u64) -> String {
    let mut doc = String::with_capacity(fields as usize * 16);
    doc.push('{');
    for i in 0..fields {
        if i > 0 {
            doc.push(',');
        }
        let _ = write!(doc, "\"f{i:06}\":{i}");
    }
    doc.push('}');
    doc
}

/// 服务端 `INFO commandstats` 里 `JSON.OBJKEYS` 的调用次数。valkey 写成大写，别家小写。
async fn objkeys_calls(server: &Server) -> Result<u64, String> {
    let mut info = redis::cmd("INFO");
    info.arg("commandstats");
    let text = match server.raw(info).await? {
        redis::Value::BulkString(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        redis::Value::VerbatimString { text, .. } => text,
        other => return Err(format!("INFO commandstats: {other:?}")),
    };
    for line in text.lines() {
        let Some((command, stats)) = line
            .strip_prefix("cmdstat_")
            .and_then(|rest| rest.split_once(':'))
        else {
            continue;
        };
        if command.eq_ignore_ascii_case("json.objkeys") {
            return stats
                .split(',')
                .find_map(|stat| stat.strip_prefix("calls="))
                .and_then(|calls| calls.parse().ok())
                .ok_or_else(|| format!("unreadable stats: {line}"));
        }
    }
    Ok(0)
}

async fn wide_objects(server: &Server, prefix: &str) -> Result<(), String> {
    let (state, id) = (&server.state, server.id.as_str());
    let wide = format!("{prefix}wide");
    let wider = format!("{prefix}wider");
    let plain_names = format!("{prefix}plain");
    let escaped_names = format!("{prefix}escaped");
    server
        .json_set(&wide, b"$", wide_doc(50_001).as_bytes())
        .await?;
    server
        .json_set(&wider, b"$", wide_doc(200_001).as_bytes())
        .await?;

    let before = objkeys_calls(server).await?;
    let plain = get_object_keys(state, id, &wide, &[], false)
        .await
        .map_err(|err| format!("50,001 fields: {err:?}"))?;
    if plain
        != (JsonObjectKeys::TooWide {
            len: 50_001,
            can_force: true,
        })
    {
        return Err(format!("50,001 fields: {plain:?}"));
    }
    let wider_forced = get_object_keys(state, id, &wider, &[], true)
        .await
        .map_err(|err| format!("200,001 fields: {err:?}"))?;
    if wider_forced
        != (JsonObjectKeys::TooWide {
            len: 200_001,
            can_force: false,
        })
    {
        return Err(format!("200,001 fields, forced: {wider_forced:?}"));
    }
    // 门槛以上没有发 OBJKEYS：看服务端的调用计数，不看结果
    let after = objkeys_calls(server).await?;
    if after != before {
        return Err(format!("OBJKEYS was sent: calls {before} -> {after}"));
    }

    match get_object_keys(state, id, &wide, &[], true).await {
        Ok(JsonObjectKeys::Listed { len: 50_001, names }) if names.len() == 50_001 => {}
        Ok(JsonObjectKeys::Listed { len, .. }) => return Err(format!("forced listing: {len}")),
        other => return Err(format!("forced listing: {other:?}")),
    }
    let forced = objkeys_calls(server).await?;
    if forced != after + 1 {
        return Err(format!(
            "force should send one OBJKEYS: {after} -> {forced}"
        ));
    }

    // 数量没超，名单过 IPC 的载荷超了：整份拒绝。25 个 100 KiB 的名字，原始字节都是 2.5 MB；
    // 由控制字符组成的那一份在 JSON 里转义成 \u0001，载荷约 15 MB，超过 12 MiB
    for (key, fill, listed) in [(&plain_names, 'x', true), (&escaped_names, '\u{1}', false)] {
        let mut doc = String::from("{");
        for i in 0..25 {
            if i > 0 {
                doc.push(',');
            }
            let name = format!("{i:02}{}", fill.to_string().repeat(100 * 1024));
            let _ = write!(doc, "{}:{i}", serde_json::to_string(&name).unwrap());
        }
        doc.push('}');
        server.json_set(key, b"$", doc.as_bytes()).await?;
        let result = get_object_keys(state, id, key, &[], false).await;
        if listed {
            if !matches!(result, Ok(JsonObjectKeys::Listed { len: 25, .. })) {
                return Err(format!("2.5 MB of plain names: {:?}", result.map(|_| ())));
            }
        } else {
            expect_code(
                "names whose escaped payload is over the limit",
                result,
                "redis.json_keys_too_large",
            )?;
        }
    }
    Ok(())
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn wide_objects_send_objkeys_only_when_asked() {
    let mut failures = Vec::new();
    for server in open_servers().await {
        let prefix = format!("json:e2e:wide:{}:", uuid::Uuid::new_v4());
        let result = wide_objects(&server, &prefix).await;
        let doomed: Vec<String> = ["wide", "wider", "plain", "escaped"]
            .iter()
            .map(|suffix| format!("{prefix}{suffix}"))
            .collect();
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

/// 只读 ACL 用户：`+@read`，加上建连要的 `PING`（它在 `@connection` 里，不在 `@read` 里）。
/// RedisJSON 2.6（Stack 7.2）与 Dragonfly 没把 JSON 的读命令放进 `@read`，逐条授权。
async fn create_reader(admin: &Server, user: &str) -> Result<(), String> {
    let mut drop = redis::cmd("ACL");
    drop.arg("DELUSER").arg(user);
    admin.raw(drop).await?;
    let mut create = redis::cmd("ACL");
    create
        .arg("SETUSER")
        .arg(user)
        .arg("on")
        .arg(">pw")
        .arg("~*")
        .arg("+@read")
        .arg("+ping");
    if matches!(admin.flavor, Flavor::Stack72 | Flavor::Dragonfly) {
        for command in [
            "json.get",
            "json.type",
            "json.objlen",
            "json.arrlen",
            "json.strlen",
            "json.objkeys",
        ] {
            create.arg(format!("+{command}"));
        }
    }
    match admin.raw(create).await? {
        redis::Value::Okay => Ok(()),
        other => Err(format!("ACL SETUSER: {other:?}")),
    }
}

async fn reader_reads_the_tree(admin: &Server, reader: &Server, key: &str) -> Result<(), String> {
    let big = "z".repeat(70 * 1024);
    let doc = format!(r#"{{"obj":{{"a":1,"b":"x"}},"arr":[1,"two",{{"c":3}}],"big":"{big}"}}"#);
    admin.json_set(key, b"$", doc.as_bytes()).await?;
    let (state, id) = (&reader.state, reader.id.as_str());

    // 这个用户真的只读：写、MULTI、EVAL 都被服务端拒绝
    let mut set = redis::cmd("JSON.SET");
    set.arg(key).arg("$['obj']['a']").arg("2");
    let mut eval = redis::cmd("EVAL");
    eval.arg("return 1").arg(0);
    for command in [set, redis::cmd("MULTI"), eval] {
        match reader.raw(command).await {
            Err(err) if err.contains("PermissionDenied") => {}
            other => return Err(format!("the reader is not read-only: {other:?}")),
        }
    }

    let root = get_node(state, id, key, &[])
        .await
        .map_err(|err| format!("node: {err:?}"))?;
    if root != ok(JsonValue::Object { len: 3 }) {
        return Err(format!("root: {root:?}"));
    }
    let names = match get_object_keys(state, id, key, &[], false).await {
        Ok(JsonObjectKeys::Listed { len: 3, names }) => names,
        other => return Err(format!("object keys: {other:?}")),
    };
    let names: Vec<String> = names
        .iter()
        .map(|name| b64(name.text.as_deref().unwrap_or_default()))
        .collect();
    let entries = get_object_window(state, id, key, &[], &names)
        .await
        .map_err(|err| format!("root window: {err:?}"))?;
    if entries
        .iter()
        .any(|entry| !matches!(entry, JsonEntry::Ok { .. }))
    {
        return Err(format!("root window: {entries:?}"));
    }
    let entries = get_object_window(state, id, key, &[name("obj")], &[b64("a"), b64("b")])
        .await
        .map_err(|err| format!("obj window: {err:?}"))?;
    if entries != [ok(number("1")), ok(string("x"))] {
        return Err(format!("obj window: {entries:?}"));
    }
    let window = get_array_window(state, id, key, &[name("arr")], 0, 10)
        .await
        .map_err(|err| format!("arr window: {err:?}"))?;
    let expected = JsonArrayWindow {
        len: 3,
        entries: vec![
            ok(number("1")),
            ok(string("two")),
            ok(JsonValue::Object { len: 1 }),
        ],
    };
    if window != expected {
        return Err(format!("arr window: {window:?}"));
    }
    let full = get_full_value(
        state,
        id,
        &ValueRef::Json {
            key_base64: b64(key),
            path: vec![name("big")],
        },
    )
    .await
    .map_err(|err| format!("full value: {err:?}"))?;
    if full.text.as_deref() != Some(big.as_str()) || full.total_bytes.is_some() {
        return Err(format!(
            "full value: {} bytes",
            full.text.unwrap_or_default().len()
        ));
    }
    Ok(())
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn a_read_only_acl_user_reads_the_whole_tree() {
    let mut failures = Vec::new();
    for admin in open_servers().await {
        let flavor = admin.flavor;
        let user = format!("json-reader-{}", uuid::Uuid::new_v4().simple());
        let key = format!("json:e2e:acl:{}", uuid::Uuid::new_v4());
        let result = match create_reader(&admin, &user).await {
            Ok(()) => match Server::try_open(flavor, Some((&user, "pw")), true).await {
                Ok(reader) => {
                    let result = reader_reads_the_tree(&admin, &reader, &key).await;
                    reader.close().await;
                    result
                }
                Err(err) => Err(format!("the reader could not connect: {err}")),
            },
            Err(err) => Err(err),
        };
        let mut drop = redis::cmd("ACL");
        drop.arg("DELUSER").arg(&user);
        let _ = admin.raw(drop).await;
        let cleanup = delete_keys(&admin.state, &admin.id, &[&key]).await;
        admin.close().await;
        if let Err(err) = result {
            failures.push(format!("{flavor:?}: {err}"));
        }
        if let Err(err) = cleanup {
            failures.push(format!("{flavor:?}: cleanup failed: {err:?}"));
        }
    }
    report(failures);
}

async fn array_windows(server: &Server, key: &str) -> Result<(), String> {
    let doc = r#"{"arr":[0,"one",{"two":2},[3,3,3],null,true,1.5,"x"],"obj":{"a":1}}"#;
    server.json_set(key, b"$", doc.as_bytes()).await?;
    let (state, id) = (&server.state, server.id.as_str());
    let arr = [name("arr")];

    let head = get_array_window(state, id, key, &arr, 0, 4)
        .await
        .map_err(|err| format!("{err:?}"))?;
    let expected = JsonArrayWindow {
        len: 8,
        entries: vec![
            ok(number("0")),
            ok(string("one")),
            ok(JsonValue::Object { len: 1 }),
            ok(JsonValue::Array { len: 3 }),
        ],
    };
    if head != expected {
        return Err(format!("head: {head:?}"));
    }
    let tail = get_array_window(state, id, key, &arr, 4, 10)
        .await
        .map_err(|err| format!("{err:?}"))?;
    let expected = JsonArrayWindow {
        len: 8,
        entries: vec![
            ok(JsonValue::Null),
            ok(JsonValue::Boolean { value: true }),
            ok(number("1.5")),
            ok(string("x")),
        ],
    };
    if tail != expected {
        return Err(format!("tail (past the end): {tail:?}"));
    }
    for (start, count) in [(20, 5), (3, 0)] {
        let empty = get_array_window(state, id, key, &arr, start, count)
            .await
            .map_err(|err| format!("{err:?}"))?;
        if empty
            != (JsonArrayWindow {
                len: 8,
                entries: vec![],
            })
        {
            return Err(format!("[{start}; {count}]: {empty:?}"));
        }
    }
    expect_code(
        "count 501",
        get_array_window(state, id, key, &arr, 0, 501).await,
        "redis.invalid_command",
    )?;
    // 下标进到子数组
    let nested = get_array_window(state, id, key, &[name("arr"), index(3)], 1, 5)
        .await
        .map_err(|err| format!("{err:?}"))?;
    if nested
        != (JsonArrayWindow {
            len: 3,
            entries: vec![ok(number("3")), ok(number("3"))],
        })
    {
        return Err(format!("nested: {nested:?}"));
    }

    // 数组变短
    server.cli(&format!("JSON.ARRTRIM {key} $.arr 0 2")).await?;
    let shorter = get_array_window(state, id, key, &arr, 0, 8)
        .await
        .map_err(|err| format!("{err:?}"))?;
    if shorter.len != 3 || shorter.entries.len() != 3 {
        return Err(format!("after ARRTRIM: {shorter:?}"));
    }
    expect_code(
        "an object is not an array",
        get_array_window(state, id, key, &[name("arr"), index(2)], 0, 5).await,
        "redis.json_node_changed",
    )?;
    expect_code(
        "object as array",
        get_array_window(state, id, key, &[name("obj")], 0, 5).await,
        "redis.json_node_changed",
    )?;
    expect_code(
        "missing array",
        get_array_window(state, id, key, &[name("nope")], 0, 5).await,
        "redis.json_path_missing",
    )
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn array_windows_follow_the_array() {
    let mut failures = Vec::new();
    for server in open_servers().await {
        let key = format!("json:e2e:array:{}", uuid::Uuid::new_v4());
        let result = array_windows(&server, &key).await;
        let cleanup = delete_keys(&server.state, &server.id, &[&key]).await;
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

async fn changes_are_reported(server: &Server, key: &str) -> Result<(), String> {
    let doc = r#"{"obj":{"a":1},"arr":[1,2]}"#;
    server.json_set(key, b"$", doc.as_bytes()).await?;
    let (state, id) = (&server.state, server.id.as_str());
    let full_ref = |path: Vec<JsonSegment>| ValueRef::Json {
        key_base64: b64(key),
        path,
    };

    let entries = get_object_window(state, id, key, &[name("obj")], &[b64("a"), b64("gone")])
        .await
        .map_err(|err| format!("{err:?}"))?;
    if entries != [ok(number("1")), JsonEntry::Missing] {
        return Err(format!("window with a missing name: {entries:?}"));
    }
    let node = get_node(state, id, key, &[name("nope")])
        .await
        .map_err(|err| format!("{err:?}"))?;
    if node != JsonEntry::Missing {
        return Err(format!("missing node: {node:?}"));
    }
    expect_code(
        "object keys of an array",
        get_object_keys(state, id, key, &[name("arr")], false).await,
        "redis.json_node_changed",
    )?;
    expect_code(
        "object window of an array",
        get_object_window(state, id, key, &[name("arr")], &[b64("a")]).await,
        "redis.json_node_changed",
    )?;
    expect_code(
        "object keys of a missing path",
        get_object_keys(state, id, key, &[name("nope")], false).await,
        "redis.json_path_missing",
    )?;
    expect_code(
        "full value of a number",
        get_full_value(state, id, &full_ref(vec![name("arr"), index(0)])).await,
        "redis.json_node_changed",
    )?;
    expect_code(
        "full value of a missing path",
        get_full_value(state, id, &full_ref(vec![name("nope")])).await,
        "redis.json_path_missing",
    )?;
    // 首尾空白的名字：不发命令，直接是 unaddressable
    expect_code(
        "node under an edge-whitespace name",
        get_node(state, id, key, &[name(" obj"), name("a")]).await,
        "redis.json_path_unaddressable",
    )?;

    // 展开的对象被换成数组
    server.json_set(key, b"$['obj']", b"[1]").await?;
    expect_code(
        "object replaced by an array",
        get_object_window(state, id, key, &[name("obj")], &[b64("a")]).await,
        "redis.json_node_changed",
    )?;

    // key 被删、被换成 STRING：每个入口都是 json_key_changed
    for (what, line) in [
        ("deleted", format!("DEL {key}")),
        ("replaced by a string", format!("SET {key} plain")),
    ] {
        server.cli(&line).await?;
        let code = "redis.json_key_changed";
        expect_code(what, get_node(state, id, key, &[]).await, code)?;
        expect_code(
            what,
            get_object_keys(state, id, key, &[], false).await,
            code,
        )?;
        expect_code(
            what,
            get_object_window(state, id, key, &[], &[b64("obj")]).await,
            code,
        )?;
        expect_code(
            what,
            get_array_window(state, id, key, &[name("arr")], 0, 5).await,
            code,
        )?;
        expect_code(
            what,
            get_full_value(state, id, &full_ref(vec![name("obj")])).await,
            code,
        )?;
    }
    Ok(())
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn missing_and_changed_nodes_are_reported() {
    let mut failures = Vec::new();
    for server in open_servers().await {
        let key = format!("json:e2e:changes:{}", uuid::Uuid::new_v4());
        let result = changes_are_reported(&server, &key).await;
        let cleanup = delete_keys(&server.state, &server.id, &[&key]).await;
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

async fn large_and_binary_strings(server: &Server, prefix: &str) -> Result<(), String> {
    let (state, id) = (&server.state, server.id.as_str());
    let key = format!("{prefix}big");
    // 超过成员值上限（64 KiB），带多字节字符
    let big = format!("{}中文", "y".repeat(70 * 1024));
    // 超过完整值上限（8 MiB）
    let huge = "h".repeat(9 * 1024 * 1024);
    let doc = format!(r#"{{"big":"{big}","huge":"{huge}","small":"ok"}}"#);
    server.json_set(&key, b"$", doc.as_bytes()).await?;
    let full_ref = |key: &str, field: &str| ValueRef::Json {
        key_base64: b64(key),
        path: vec![name(field)],
    };

    let entries = get_object_window(state, id, &key, &[], &[b64("big"), b64("small")])
        .await
        .map_err(|err| format!("{err:?}"))?;
    let expected = [
        ok(JsonValue::String {
            bytes: big.len() as u64,
            value: None,
        }),
        ok(string("ok")),
    ];
    if entries != expected {
        return Err(format!("window: {entries:?}"));
    }
    let value = get_full_value(state, id, &full_ref(&key, "big"))
        .await
        .map_err(|err| format!("{err:?}"))?;
    if value.text.as_deref() != Some(big.as_str()) || value.total_bytes.is_some() {
        return Err("the full value of big differs".into());
    }
    // 截断契约照旧：超过上限的带回总字节数
    let value = get_full_value(state, id, &full_ref(&key, "huge"))
        .await
        .map_err(|err| format!("{err:?}"))?;
    if value.total_bytes != Some(huge.len() as u64)
        || value.text.as_ref().map(String::len) != Some(8 * 1024 * 1024)
    {
        return Err(format!(
            "huge: total {:?}, text {:?} bytes",
            value.total_bytes,
            value.text.as_ref().map(String::len)
        ));
    }

    // 非 UTF-8 的字符串与字段名：只有 valkey-json 收
    let binary = format!("{prefix}binary");
    let mut set = redis::cmd("JSON.SET");
    set.arg(&binary)
        .arg("$")
        .arg(&b"{\"bin\":\"a\xff\xfeb\",\"k\xffey\":1}"[..]);
    let stored = server.raw(set).await;
    if server.flavor != Flavor::ValkeyBundle {
        return match stored {
            Err(_) => Ok(()),
            Ok(reply) => Err(format!("non-UTF-8 JSON was accepted: {reply:?}")),
        };
    }
    stored?;
    let names = match get_object_keys(state, id, &binary, &[], false).await {
        Ok(JsonObjectKeys::Listed { names, .. }) => names,
        other => return Err(format!("binary names: {other:?}")),
    };
    let binary_name = RedisText {
        text: None,
        base64: Some(b64(b"k\xffey")),
        total_bytes: None,
    };
    if !names.contains(&binary_name) {
        return Err(format!("binary names: {names:?}"));
    }
    let entries = get_object_window(state, id, &binary, &[], &[b64("bin"), b64(b"k\xffey")])
        .await
        .map_err(|err| format!("{err:?}"))?;
    let bytes = RedisText {
        text: None,
        base64: Some(b64(b"a\xff\xfeb")),
        total_bytes: None,
    };
    let expected = [
        ok(JsonValue::String {
            bytes: 4,
            value: Some(bytes.clone()),
        }),
        ok(number("1")),
    ];
    if entries != expected {
        return Err(format!("binary window: {entries:?}"));
    }
    let value = get_full_value(state, id, &full_ref(&binary, "bin"))
        .await
        .map_err(|err| format!("{err:?}"))?;
    if value != bytes {
        return Err(format!("binary full value: {value:?}"));
    }
    Ok(())
}

#[tokio::test]
#[serial]
#[ignore = "requires the e2e.ps1 server matrix"]
async fn large_strings_load_on_demand_and_binary_strings_stay_bytes() {
    let mut failures = Vec::new();
    for server in open_servers().await {
        let prefix = format!("json:e2e:strings:{}:", uuid::Uuid::new_v4());
        let result = large_and_binary_strings(&server, &prefix).await;
        let doomed = [format!("{prefix}big"), format!("{prefix}binary")];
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

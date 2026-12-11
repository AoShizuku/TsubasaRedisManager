//! 非 UTF-8 key 名的端到端测试。
//!
//! Redis 的 key 是任意字节。这里钉的是「一个二进制 key 不会让别的东西跟着坏」与
//! 「它本身能被原样操作」：扫描与搜索看得到它，批量删除、批量 TTL、按模式导出再导入、
//! 内存分析处理得到它，而且发回服务端的是原始字节而不是它的某种显示形式。
//!
//! 单元测试喂的是手工构造的 `redis::Value`，字节到底有没有原样到达服务端只有真服务端
//! 说了算：拿有损的 `\u{FFFD}` 去发命令，结果不是报错而是静默地「key 不存在」。
//! 集群下还要看落点：打错节点 redis-rs 会跟着 MOVED 转发，结果照样对，
//! 所以路由看服务端的 `rejected_calls`，不看结果。
//!
//! 这里直接驱动任务主循环下面那层——服务端收到的是不是原始字节，只在这一层看得到
//! （`scan_one_page_with_nodes` / `apply_ttl_for_connection` / `delete_chunk_for_connection` /
//! `export_keys_to_file` / `memory_usage_for_connection`）。

use serial_test::serial;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tsubasa_redis_manager_lib::models::{
    ConnectionConfig, RedisText, RedisValue, TaskEventItem, TtlMode,
};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, get_key_meta, open_connection, scan_keys,
};
use tsubasa_redis_manager_lib::services::task::{
    apply_ttl_for_connection, delete_chunk_for_connection, export_keys_to_file,
    import_keys_from_file, memory_result_item_for_success, memory_usage_for_connection,
    scan_and_annotate_one_page, scan_one_page_with_nodes, ExportScope, TransferCounts, TransferEnd,
    TtlSpec,
};
use tsubasa_redis_manager_lib::services::values::{
    delete_keys, get_string_value, key_exists, rename_key, set_key_ttl, set_string_value,
};
use tsubasa_redis_manager_lib::state::AppState;

const LOCAL_VDS_ENV_HELP: &str = "Copy scripts/ci/local-vds.env.example.ps1 to scripts/ci/local-vds.env.ps1 for ignored VDS E2E tests.";

/// 每个 e2e 文件占一个 db，免得别处留下的 key 拖慢这里的 SCAN
const DB: i64 = 9;

fn optional_env_string(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn redis_host() -> String {
    optional_env_string("BINARY_KEYS_REDIS_HOST")
        .or_else(|| optional_env_string("PHASE2_HOST"))
        .unwrap_or_else(|| {
            panic!(
                "BINARY_KEYS_REDIS_HOST or PHASE2_HOST must be set to run ignored VDS E2E tests. {LOCAL_VDS_ENV_HELP}"
            );
        })
}

fn env_port(key: &str, fallback: &str, default: u16) -> u16 {
    std::env::var(key)
        .or_else(|_| std::env::var(fallback))
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn standalone_port() -> u16 {
    env_port("BINARY_KEYS_REDIS_PORT", "PHASE2_STANDALONE_PORT", 16379)
}

fn config() -> ConnectionConfig {
    ConnectionConfig {
        host: redis_host(),
        port: standalone_port(),
        auth: None,
        username: None,
        db: Some(DB),
        name: Some("binary-keys".into()),
        separator: Some(":".into()),
        connection_read_only: Some(false),
        cluster: None,
        ssl_options: None,
        ssh_options: None,
        sentinel_options: None,
    }
}

fn cluster_config() -> ConnectionConfig {
    let mut config = config();
    config.host = optional_env_string("BINARY_KEYS_CLUSTER_HOST")
        .or_else(|| optional_env_string("PHASE2_CLUSTER_HOST"))
        .unwrap_or_else(redis_host);
    config.port = env_port("BINARY_KEYS_CLUSTER_PORT", "PHASE2_CLUSTER_PORT", 17000);
    // 集群没有 db 的概念
    config.db = None;
    config.cluster = Some(true);
    config.name = Some("binary-keys-cluster".into());
    config
}

/// 旁路的直连：造非 UTF-8 的 key、读回原始字节。
async fn direct() -> redis::aio::MultiplexedConnection {
    let client = redis::Client::open(format!(
        "redis://{}:{}/{DB}",
        redis_host(),
        standalone_port()
    ))
    .expect("direct client");
    client
        .get_multiplexed_async_connection()
        .await
        .expect("direct connection")
}

fn with_token(prefix: &[u8], token: &uuid::Uuid) -> Vec<u8> {
    let mut key = prefix.to_vec();
    key.extend_from_slice(token.to_string().as_bytes());
    key
}

/// 前缀本身是二进制、中间一段是二进制、以 `\0` 开头，再加一个文本 key 做对照。
/// 全部以 token 结尾，模式 `*<token>` 一次扫到它们。
fn standalone_keys(token: &uuid::Uuid) -> Vec<Vec<u8>> {
    let mut keys = vec![
        with_token(b"\xff\xfe:bin:", token),
        with_token(b"user:\xff:", token),
        with_token(b"\x00lead:", token),
        with_token(b"plain:", token),
    ];
    keys.sort();
    keys
}

fn relative(seconds: i64) -> TtlSpec {
    TtlSpec {
        mode: TtlMode::Relative,
        value: Some(seconds),
        condition: None,
    }
}

fn not_cancelled() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

async fn seed(connection: &mut redis::aio::MultiplexedConnection, keys: &[Vec<u8>]) {
    for key in keys {
        redis::cmd("SET")
            .arg(key)
            .arg(key)
            .query_async::<()>(connection)
            .await
            .expect("seed");
    }
}

async fn del_all(connection: &mut redis::aio::MultiplexedConnection, keys: &[Vec<u8>]) {
    for key in keys {
        let _: Result<i64, _> = redis::cmd("DEL").arg(key).query_async(connection).await;
    }
}

/// 走会话自己的扫描路径把模式扫到底，交回 `(落点, key)`。
async fn scan_all(
    state: &AppState,
    connection_id: &str,
    pattern: &str,
) -> Result<Vec<(Option<(String, u16)>, Vec<u8>)>, String> {
    let runtime = {
        let sessions = state.sessions.lock().await;
        sessions
            .get(connection_id)
            .map(|session| session.runtime.clone())
            .ok_or_else(|| "connection not found".to_string())?
    };
    let mut executor = runtime.executor.lock().await;
    let mut cursor = "0".to_string();
    let mut found = Vec::new();
    for _ in 0..1000 {
        let page = scan_one_page_with_nodes(&mut executor, &cursor, Some(pattern), 500)
            .await
            .map_err(|err| format!("scan failed: {err}"))?;
        for batch in page.batches {
            for key in batch.keys {
                found.push((batch.node.clone(), key));
            }
        }
        cursor = page.cursor;
        if cursor == "0" {
            return Ok(found);
        }
    }
    Err("scan did not finish".into())
}

fn read_export_keys(path: &Path) -> Vec<Vec<u8>> {
    let mut keys = std::fs::read_to_string(path)
        .expect("export file")
        .lines()
        .map(|line| {
            let hex = line.split(',').next().expect("key column");
            (0..hex.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).expect("hex"))
                .collect::<Vec<u8>>()
        })
        .collect::<Vec<_>>();
    keys.sort();
    keys
}

fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// 读侧交回的 key 名 → 原始字节。合法 UTF-8 给 `text`，否则给 `base64`，恰好一个非空。
fn key_bytes(key: &RedisText) -> Vec<u8> {
    use base64::Engine;
    assert!(key.total_bytes.is_none(), "key names are never truncated");
    match (&key.text, &key.base64) {
        (Some(text), None) => text.as_bytes().to_vec(),
        (None, Some(base64)) => base64::engine::general_purpose::STANDARD
            .decode(base64)
            .expect("base64"),
        other => panic!("exactly one of text / base64 must be set, got {other:?}"),
    }
}

fn completed(end: TransferEnd) -> TransferCounts {
    match end {
        TransferEnd::Completed { counts, .. } => counts,
        other => panic!("expected the transfer to complete, got {other:?}"),
    }
}

/// 扫描、批量 TTL、按模式导出、批量删除、再导入：每一步都要处理到全部四个 key，
/// 而且是按原始字节处理 —— 有损的显示形式发出去只会落空。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn batch_paths_carry_binary_keys_verbatim() {
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let mut raw = direct().await;
    let token = uuid::Uuid::new_v4();
    let keys = standalone_keys(&token);
    let pattern = format!("*{token}");
    let dir = tempfile::tempdir().expect("temp dir");
    let output = dir.path().join("export.csv");
    seed(&mut raw, &keys).await;

    let result = async {
        let mut scanned = scan_all(&state, &id, &pattern)
            .await?
            .into_iter()
            .map(|(_, key)| key)
            .collect::<Vec<_>>();
        scanned.sort();
        if scanned != keys {
            return Err(format!(
                "scan should see every key verbatim, got {scanned:?}"
            ));
        }

        // 侧栏的取值路径：一页里有二进制 key，其余 key 照样在，二进制的那几个以 base64 交回
        let mut sidebar = Vec::new();
        let mut cursor = "0".to_string();
        loop {
            let page = scan_keys(&state, &id, &cursor, Some(pattern.clone()), Some(500), true)
                .await
                .map_err(|err| format!("sidebar scan failed: {err}"))?;
            for entry in &page.keys {
                if entry.key_type.as_deref() != Some("string") || entry.ttl != Some(-1) {
                    return Err(format!("every entry should be annotated, got {entry:?}"));
                }
            }
            sidebar.extend(page.keys.iter().map(|entry| key_bytes(&entry.key)));
            if page.completed {
                break;
            }
            cursor = page.cursor;
        }
        sidebar.sort();
        if sidebar != keys {
            return Err(format!(
                "the sidebar scan should list every key, got {sidebar:?}"
            ));
        }

        // 搜索任务的页循环（`run_scan_task` 逐页调的就是它）
        let mut searched = Vec::new();
        let mut cursor = "0".to_string();
        {
            let runtime = {
                let sessions = state.sessions.lock().await;
                sessions.get(&id).expect("session").runtime.clone()
            };
            let mut executor = runtime.executor.lock().await;
            loop {
                let (next, entries) =
                    scan_and_annotate_one_page(&mut executor, &cursor, Some(&pattern), 500, false)
                        .await
                        .map_err(|err| format!("search page failed: {err}"))?;
                searched.extend(entries.iter().map(|entry| key_bytes(&entry.key)));
                if next == "0" {
                    break;
                }
                cursor = next;
            }
        }
        searched.sort();
        if searched != keys {
            return Err(format!(
                "the search task should list every key, got {searched:?}"
            ));
        }

        let ttl = apply_ttl_for_connection(&state, &id, &scanned, None, &relative(600), false)
            .await
            .map_err(|err| format!("batch ttl failed: {err}"))?;
        if ttl.succeeded != 4 {
            return Err(format!(
                "batch ttl should change all four keys, got {ttl:?}"
            ));
        }
        for key in &keys {
            let left: i64 = redis::cmd("TTL")
                .arg(key)
                .query_async(&mut raw)
                .await
                .map_err(|err| err.to_string())?;
            if !(590..=600).contains(&left) {
                return Err(format!("{key:?} should carry the new ttl, got {left}"));
            }
        }

        let exported = completed(
            export_keys_to_file(
                &state,
                &id,
                ExportScope {
                    keys: vec![],
                    patterns: vec![pattern.clone()],
                    scan_count: 500,
                },
                &output,
                &not_cancelled(),
                &mut (),
            )
            .await,
        );
        if exported.succeeded != 4 || read_export_keys(&output) != keys {
            return Err(format!(
                "pattern export should dump every key by its bytes, got {exported:?}"
            ));
        }

        let deleted = delete_chunk_for_connection(&state, &id, &scanned, None, false)
            .await
            .map_err(|err| format!("batch delete failed: {err}"))?;
        if deleted != 4 {
            return Err(format!(
                "batch delete should remove all four keys, got {deleted}"
            ));
        }

        let imported = completed(
            import_keys_from_file(&state, &id, &output, false, &not_cancelled(), &mut ()).await,
        );
        if imported.succeeded != 4 {
            return Err(format!(
                "import should restore all four keys, got {imported:?}"
            ));
        }
        for key in &keys {
            let value: Vec<u8> = redis::cmd("GET")
                .arg(key)
                .query_async(&mut raw)
                .await
                .map_err(|err| err.to_string())?;
            if value != *key {
                return Err(format!(
                    "{key:?} should round-trip through export and import"
                ));
            }
        }
        Ok::<_, String>(())
    }
    .await;

    del_all(&mut raw, &keys).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");
    result.expect("batch paths should handle binary keys");
}

/// 内存分析逐个 key 量 `MEMORY USAGE`：二进制 key 要量到它本身 —— 有损转换出来的名字
/// 不存在，服务端回 nil、记成 0 字节，不会报错。结果项里的 key 以 `RedisText.base64`
/// 交回原始字节。任务循环里每个 key 的那一步就是
/// `memory_usage_for_connection` + `memory_result_item_for_success`。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn memory_analysis_measures_binary_keys_by_their_bytes() {
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let mut raw = direct().await;
    let token = uuid::Uuid::new_v4();
    let keys = standalone_keys(&token);
    let pattern = format!("*{token}");
    seed(&mut raw, &keys).await;

    let result = async {
        let mut measured = Vec::new();
        for (_, key) in scan_all(&state, &id, &pattern).await? {
            let size = memory_usage_for_connection(&state, &id, &key)
                .await
                .map_err(|err| format!("MEMORY USAGE failed: {err}"))?;
            // 不设下限、不设条数上限：每个量到的 key 都该出一项
            match memory_result_item_for_success(&key, size, None, measured.len(), usize::MAX) {
                Some(TaskEventItem::Memory { key, size }) => measured.push((key, size)),
                other => {
                    return Err(format!(
                        "every measured key should yield a memory item, got {other:?}"
                    ))
                }
            }
        }

        let mut listed = measured
            .iter()
            .map(|(key, _)| key_bytes(key))
            .collect::<Vec<_>>();
        listed.sort();
        if listed != keys {
            return Err(format!(
                "memory analysis should list every key verbatim, got {listed:?}"
            ));
        }
        let mut binary = 0;
        for (key, size) in &measured {
            let bytes = key_bytes(key);
            if *size == 0 {
                return Err(format!(
                    "{bytes:?} should be measured on the key itself, got 0 bytes"
                ));
            }
            if std::str::from_utf8(&bytes).is_err() {
                binary += 1;
                if key.text.is_some() || key.base64.is_none() {
                    return Err(format!(
                        "a non-UTF-8 key should come back as base64, got {key:?}"
                    ));
                }
            }
        }
        if binary != 2 {
            return Err(format!(
                "the fixture has two non-UTF-8 keys, the analysis listed {binary}"
            ));
        }
        Ok::<_, String>(())
    }
    .await;

    del_all(&mut raw, &keys).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");
    result.expect("memory analysis should measure binary keys");
}

/// 集群下的批量 TTL 与批量删除：扫回来的 key 按落点分组，每个节点一次
/// `apply_ttl_for_connection` / `delete_chunk_for_connection` 把整组打回去。
///
/// 计数说明发出去的是扫到的原始字节：有损转换出来的名字不存在，`EXPIRE` / `DEL` 回 0。
/// 但计数证明不了路由：打错节点 redis-rs 会跟着 MOVED 转发，结果照样对。路由的断言是
/// 前后各主节点 `EXPIRE` / `DEL` 的 `rejected_calls` 没有增加，即每组都打到了扫出它的节点上。
/// fixture 里一对 key 的 hashtag 是一个非法 UTF-8 字节（同槽位），另有 30 个二进制 key
/// 散在各槽位，分到不止一个主节点上。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn cluster_batches_route_binary_keys_by_their_bytes() {
    let state = AppState::default();
    let opened = open_connection(&state, cluster_config())
        .await
        .expect("cluster connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let mut keys = vec![
        with_token(b"{\xff}x:", &token),
        with_token(b"{\xff}y:", &token),
        with_token(b"plain:", &token),
    ];
    // 30 个散在各槽位的二进制 key，足以分到三个主节点上
    for index in 0..30 {
        let mut prefix = b"bin:\xfe:".to_vec();
        prefix.extend_from_slice(format!("{index}:").as_bytes());
        keys.push(with_token(&prefix, &token));
    }
    keys.sort();
    let pattern = format!("*{token}");

    let runtime = {
        let sessions = state.sessions.lock().await;
        sessions.get(&id).expect("session").runtime.clone()
    };
    let exec = |command: redis::Cmd| {
        let runtime = runtime.clone();
        async move { runtime.executor.lock().await.query_raw(command).await }
    };

    let result = async {
        for key in &keys {
            let mut set = redis::cmd("SET");
            set.arg(key).arg("v");
            exec(set)
                .await
                .map_err(|err| format!("seed failed: {err}"))?;
        }

        let mut groups: BTreeMap<(String, u16), Vec<Vec<u8>>> = BTreeMap::new();
        for (node, key) in scan_all(&state, &id, &pattern).await? {
            let node = node.ok_or_else(|| "a cluster batch must carry its node".to_string())?;
            groups.entry(node).or_default().push(key);
        }
        let mut seen = groups.values().flatten().cloned().collect::<Vec<_>>();
        seen.sort();
        if seen != keys {
            return Err(format!("cluster scan should see every key, got {seen:?}"));
        }
        if groups.len() < 2 {
            return Err(format!(
                "the fixture should spread across more than one master, got {} node(s)",
                groups.len()
            ));
        }

        let before = rejected_batch_calls(&state, &id).await?;
        let mut changed = 0;
        let mut deleted = 0;
        for ((host, port), group) in &groups {
            let node = Some((host.as_str(), *port));
            changed += apply_ttl_for_connection(&state, &id, group, node, &relative(600), false)
                .await
                .map_err(|err| format!("batch ttl failed: {err}"))?
                .succeeded;
            deleted += delete_chunk_for_connection(&state, &id, group, node, false)
                .await
                .map_err(|err| format!("batch delete failed: {err}"))?;
        }
        let rejected = rejected_batch_calls(&state, &id).await? - before;

        let total = keys.len() as u64;
        if changed != total || deleted != total {
            return Err(format!(
                "every key should be reached: ttl {changed}, deleted {deleted}, expected {total}"
            ));
        }
        // 这一条才是路由的断言，上面几条在路由全错时也会通过
        if rejected != 0 {
            return Err(format!(
                "{rejected} EXPIRE/DEL call(s) were sent to a node that does not own the slot and got MOVED"
            ));
        }
        Ok::<_, String>(())
    }
    .await;

    for key in &keys {
        let mut del = redis::cmd("DEL");
        del.arg(key);
        let _ = exec(del).await;
    }
    close_connection(&state, &id)
        .await
        .expect("connection should close");
    result.expect("cluster batches should handle binary keys");
}

/// 集群各主节点上 `EXPIRE` 与 `DEL` 被 MOVED 拒掉的累计次数（`INFO commandstats` 的
/// `rejected_calls`，Redis 7.0+）。理由见 `redis_phase5b.rs` 的 `rejected_del_calls`。
async fn rejected_batch_calls(state: &AppState, connection_id: &str) -> Result<u64, String> {
    let result = execute_cli(state, connection_id, "CLUSTER NODES")
        .await
        .map_err(|err| format!("CLUSTER NODES failed: {err}"))?;
    let RedisValue::String(nodes) = result.value else {
        return Err(format!(
            "CLUSTER NODES returned an unexpected shape: {:?}",
            result.value
        ));
    };

    let mut total = 0;
    for line in nodes.lines() {
        // <id> <ip:port@cport[,hostname]> <flags> …
        let mut fields = line.split_whitespace();
        let (Some(_), Some(address), Some(flags)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if !flags.split(',').any(|flag| flag == "master") {
            continue;
        }
        let address = address.split('@').next().unwrap_or(address);
        let client = redis::Client::open(format!("redis://{address}/"))
            .map_err(|err| format!("bad node address {address}: {err}"))?;
        let mut connection = client
            .get_multiplexed_async_connection()
            .await
            .map_err(|err| format!("connect to {address} failed: {err}"))?;
        let info: String = redis::cmd("INFO")
            .arg("commandstats")
            .query_async(&mut connection)
            .await
            .map_err(|err| format!("INFO commandstats on {address} failed: {err}"))?;
        for stat in ["cmdstat_expire", "cmdstat_del"] {
            total += rejected_calls(&info, stat).map_err(|err| format!("{address}: {err}"))?;
        }
    }
    Ok(total)
}

/// 一个节点从没执行过这条命令时没有那一行，计 0；有那一行却没有 `rejected_calls`，
/// 说明服务端早于 Redis 7.0，这时数不出来，必须报错而不是当成 0。
fn rejected_calls(info: &str, stat: &str) -> Result<u64, String> {
    let Some(fields) = info
        .lines()
        .find_map(|line| line.trim().strip_prefix(stat)?.strip_prefix(':'))
    else {
        return Ok(0);
    };
    fields
        .split(',')
        .find_map(|field| field.strip_prefix("rejected_calls="))
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| "commandstats has no rejected_calls (needs Redis 7.0+)".to_string())
}

/// 单 key 命令收的是原始字节：写值、取值、改 TTL、元信息、改名成文本名再改回来、删除，
/// 每一步都落在那个二进制 key 上，而不是某个有损转换出来的同名文本 key。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn single_key_commands_reach_the_binary_key() {
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let id = opened.connection_id.clone();
    let mut raw = direct().await;
    let token = uuid::Uuid::new_v4();
    let key = with_token(b"user:\xff:", &token);
    // 有损转换会得到的那个名字：命令若是按它发的，会读写到这个 key 上
    let lossy = String::from_utf8_lossy(&key).into_owned().into_bytes();
    let renamed = with_token(b"renamed:", &token);
    let value = b"\x00\xff value".to_vec();

    let result = async {
        set_string_value(&state, &id, &key, &base64_encode(&value))
            .await
            .map_err(|err| format!("set failed: {err}"))?;
        let stored: Vec<u8> = redis::cmd("GET")
            .arg(&key)
            .query_async(&mut raw)
            .await
            .map_err(|err| err.to_string())?;
        if stored != value {
            return Err("the value should land on the binary key".into());
        }
        let read = get_string_value(&state, &id, &key)
            .await
            .map_err(|err| format!("get failed: {err}"))?;
        if read.base64 != Some(base64_encode(&value)) {
            return Err(format!(
                "the value should read back byte for byte, got {read:?}"
            ));
        }

        set_key_ttl(&state, &id, &key, TtlMode::Relative, Some(600))
            .await
            .map_err(|err| format!("ttl failed: {err}"))?;
        let meta = get_key_meta(&state, &id, &key)
            .await
            .map_err(|err| format!("meta failed: {err}"))?;
        if key_bytes(&meta.key) != key
            || meta.key_type.as_deref() != Some("string")
            || !(590..=600).contains(&meta.ttl)
        {
            return Err(format!("meta should describe the binary key, got {meta:?}"));
        }

        rename_key(&state, &id, &key, &renamed)
            .await
            .map_err(|err| format!("rename failed: {err}"))?;
        if key_exists(&state, &id, &key)
            .await
            .map_err(|err| err.to_string())?
            || !key_exists(&state, &id, &renamed)
                .await
                .map_err(|err| err.to_string())?
        {
            return Err("rename should move the binary key to the text name".into());
        }
        // 改名的目标同样是字节：改回那个二进制名
        rename_key(&state, &id, &renamed, &key)
            .await
            .map_err(|err| format!("rename back failed: {err}"))?;
        if !key_exists(&state, &id, &key)
            .await
            .map_err(|err| err.to_string())?
            || key_exists(&state, &id, &renamed)
                .await
                .map_err(|err| err.to_string())?
        {
            return Err("rename should move the text key back to the binary name".into());
        }

        let deleted = delete_keys(&state, &id, std::slice::from_ref(&key))
            .await
            .map_err(|err| format!("delete failed: {err}"))?;
        let left: i64 = redis::cmd("EXISTS")
            .arg(&key)
            .query_async(&mut raw)
            .await
            .map_err(|err| err.to_string())?;
        if deleted != 1 || left != 0 {
            return Err(format!(
                "delete should remove the binary key itself: deleted {deleted}, still there {left}"
            ));
        }
        let stray: i64 = redis::cmd("EXISTS")
            .arg(&lossy)
            .query_async(&mut raw)
            .await
            .map_err(|err| err.to_string())?;
        if stray != 0 {
            return Err("nothing should have been written under the lossy name".into());
        }
        Ok::<_, String>(())
    }
    .await;

    del_all(&mut raw, &[key, lossy, renamed]).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");
    result.expect("single-key commands should take raw bytes");
}

/// 集群槽位按字节算：hashtag 是 `\xff` 的 key 与有损转换后的 `\u{FFFD}` 落在不同槽位上，
/// 元信息报的必须是前者。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn cluster_slot_is_computed_from_the_key_bytes() {
    let state = AppState::default();
    let opened = open_connection(&state, cluster_config())
        .await
        .expect("cluster connection should open");
    let id = opened.connection_id.clone();
    let token = uuid::Uuid::new_v4();
    let key = with_token(b"{\xff}x:", &token);
    let lossy = String::from_utf8_lossy(&key).into_owned().into_bytes();

    let result = async {
        set_string_value(&state, &id, &key, &base64_encode(b"v"))
            .await
            .map_err(|err| format!("set failed: {err}"))?;
        let meta = get_key_meta(&state, &id, &key)
            .await
            .map_err(|err| format!("meta failed: {err}"))?;
        let runtime = {
            let sessions = state.sessions.lock().await;
            sessions.get(&id).expect("session").runtime.clone()
        };
        let slot_of = |bytes: Vec<u8>| {
            let runtime = runtime.clone();
            async move {
                let mut command = redis::cmd("CLUSTER");
                command.arg("KEYSLOT").arg(bytes);
                let value = runtime.executor.lock().await.query_raw(command).await;
                value.ok().and_then(|value| redis::from_redis_value::<u16>(value).ok())
            }
        };
        let expected = slot_of(key.clone()).await;
        let lossy_slot = slot_of(lossy.clone()).await;
        if expected.is_none() || expected == lossy_slot {
            return Err(format!(
                "the fixture should put the two spellings on different slots: {expected:?} vs {lossy_slot:?}"
            ));
        }
        if meta.slot != expected || meta.key_type.as_deref() != Some("string") {
            return Err(format!("meta should report the byte slot {expected:?}, got {meta:?}"));
        }
        Ok::<_, String>(())
    }
    .await;

    let _ = delete_keys(&state, &id, &[key]).await;
    close_connection(&state, &id)
        .await
        .expect("connection should close");
    result.expect("cluster slots should follow the key bytes");
}

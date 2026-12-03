//! 导出 / 导入 Key 的端到端测试。
//!
//! 单元测试喂的是手工构造的 `redis::Value`，这里要钉的是真实服务端的行为：
//!
//! - `DUMP` 的字节与 `PTTL` 的毫秒能原样搬回去：二进制值、非 UTF-8 的 key 名、带 TTL 的 key。
//! - 模式路径与批量任务是同一条：原样使用，扫到底，集群下每批按落点整批 pipeline。
//!   **落点对不对要看服务端的 `rejected_calls`**——打错节点结果照样正确，
//!   redis-rs 会跟着 MOVED 转发（见 `redis_phase5b.rs` 的 `rejected_del_calls`）。
//! - 取消不留文件，目标路径上原有的文件不动。
//!
//! 任务的启动入口要 `AppHandle`，这里没有，所以直接驱动它下面那层
//! （`export_keys_to_file`），进度出口传 `()`。

use serial_test::serial;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tsubasa_redis_manager_lib::models::{ConnectionConfig, RedisValue};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::task::{
    export_keys_to_file, part_path, ExportScope, TransferCounts, TransferEnd,
};
use tsubasa_redis_manager_lib::state::AppState;

const LOCAL_VDS_ENV_HELP: &str = "Copy scripts/ci/local-vds.env.example.ps1 to scripts/ci/local-vds.env.ps1 for ignored VDS E2E tests.";

/// 每个 e2e 文件占一个 db，免得别处留下的 key 拖慢这里的 SCAN
const DB: i64 = 10;

fn optional_env_string(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn redis_host() -> String {
    optional_env_string("TRANSFER_REDIS_HOST")
        .or_else(|| optional_env_string("PHASE2_HOST"))
        .unwrap_or_else(|| {
            panic!(
                "TRANSFER_REDIS_HOST or PHASE2_HOST must be set to run ignored VDS E2E tests. {LOCAL_VDS_ENV_HELP}"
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
    env_port("TRANSFER_REDIS_PORT", "PHASE2_STANDALONE_PORT", 16379)
}

fn config() -> ConnectionConfig {
    ConnectionConfig {
        host: redis_host(),
        port: standalone_port(),
        auth: None,
        username: None,
        db: Some(DB),
        name: Some("transfer".into()),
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
    config.host = optional_env_string("TRANSFER_CLUSTER_HOST")
        .or_else(|| optional_env_string("PHASE2_CLUSTER_HOST"))
        .unwrap_or_else(redis_host);
    config.port = env_port("TRANSFER_CLUSTER_PORT", "PHASE2_CLUSTER_PORT", 17000);
    // 集群没有 db 的概念
    config.db = None;
    config.cluster = Some(true);
    config.name = Some("transfer-cluster".into());
    config
}

/// 旁路的直连：造二进制值、读回原始字节、查 TTL。功能路径的 key 名只收 UTF-8，
/// 造非 UTF-8 的 key 与值只能绕过它。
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

fn not_cancelled() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn scope(keys: Vec<Vec<u8>>, patterns: Vec<String>) -> ExportScope {
    ExportScope {
        keys,
        patterns,
        scan_count: 500,
    }
}

fn completed(end: TransferEnd) -> TransferCounts {
    match end {
        TransferEnd::Completed { counts, .. } => counts,
        other => panic!("expected the transfer to complete, got {other:?}"),
    }
}

fn decode_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex"))
        .collect()
}

/// 读导出文件：`key -> (payload, ttl)`。
fn read_export(path: &Path) -> Vec<(Vec<u8>, Vec<u8>, i64)> {
    std::fs::read_to_string(path)
        .expect("export file")
        .lines()
        .map(|line| {
            let parts = line.split(',').collect::<Vec<_>>();
            assert_eq!(parts.len(), 3, "bad export line {line}");
            (
                decode_hex(parts[0]),
                decode_hex(parts[1]),
                parts[2].parse().expect("ttl"),
            )
        })
        .collect()
}

async fn del_all(connection: &mut redis::aio::MultiplexedConnection, keys: &[Vec<u8>]) {
    for key in keys {
        let _: Result<i64, _> = redis::cmd("DEL").arg(key).query_async(connection).await;
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn pattern_and_explicit_export_dumps_bytes_and_ttls_verbatim() {
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let mut raw = direct().await;
    let token = uuid::Uuid::new_v4();
    let plain = format!("transfer:{token}:plain").into_bytes();
    let binary_value = format!("transfer:{token}:bin").into_bytes();
    let hash = format!("transfer:{token}:hash").into_bytes();
    let unicode = format!("transfer:{token}:中文").into_bytes();
    // 非 UTF-8 的 key 名只能从显式列表进来（SCAN 回来的必须是 UTF-8），而且不在模式里
    let mut binary_key = b"transfer-bin-\xff\x00:".to_vec();
    binary_key.extend_from_slice(token.to_string().as_bytes());
    let all = vec![
        plain.clone(),
        binary_value.clone(),
        hash.clone(),
        unicode.clone(),
        binary_key.clone(),
    ];
    let dir = tempfile::tempdir().expect("temp dir");
    let output = dir.path().join("export.csv");
    let bytes: &[u8] = &[0, 159, 146, 150, 255, b'\n', b','];

    let result = async {
        redis::cmd("SET")
            .arg(&plain)
            .arg("hello")
            .query_async::<()>(&mut raw)
            .await
            .map_err(|err| err.to_string())?;
        redis::cmd("SET")
            .arg(&binary_value)
            .arg(bytes)
            .arg("PX")
            .arg(600_000)
            .query_async::<()>(&mut raw)
            .await
            .map_err(|err| err.to_string())?;
        redis::cmd("HSET")
            .arg(&hash)
            .arg("f")
            .arg("v")
            .query_async::<()>(&mut raw)
            .await
            .map_err(|err| err.to_string())?;
        redis::cmd("SET")
            .arg(&unicode)
            .arg("值")
            .query_async::<()>(&mut raw)
            .await
            .map_err(|err| err.to_string())?;
        redis::cmd("SET")
            .arg(&binary_key)
            .arg(bytes)
            .query_async::<()>(&mut raw)
            .await
            .map_err(|err| err.to_string())?;

        let counts = completed(
            export_keys_to_file(
                &state,
                &opened.connection_id,
                scope(
                    // 勾选之后被删掉的 key：记「已跳过」，不记失败
                    vec![
                        binary_key.clone(),
                        format!("transfer-gone:{token}").into_bytes(),
                    ],
                    vec![format!("transfer:{token}:*")],
                ),
                &output,
                &not_cancelled(),
                &mut (),
            )
            .await,
        );
        Ok::<_, String>(counts)
    }
    .await;

    let lines = if output.exists() {
        read_export(&output)
    } else {
        Vec::new()
    };
    let part_left = part_path(&output).exists();

    // 文件里的 payload 能 RESTORE 回一个新 key，且字节与原值一致
    let mut restored = Vec::new();
    for (key, payload, ttl) in &lines {
        let mut copy = key.clone();
        copy.extend_from_slice(b":copy");
        let restore: Result<(), _> = redis::cmd("RESTORE")
            .arg(&copy)
            .arg(*ttl)
            .arg(payload)
            .query_async(&mut raw)
            .await;
        restored.push((key.clone(), copy, restore.map_err(|err| err.to_string())));
    }
    let mut copies = Vec::new();
    let mut compared = Vec::new();
    for (key, copy, restore) in &restored {
        copies.push(copy.clone());
        if restore.is_err() {
            compared.push((key.clone(), false));
            continue;
        }
        let original: redis::Value = redis::cmd("DUMP")
            .arg(key)
            .query_async(&mut raw)
            .await
            .unwrap();
        let again: redis::Value = redis::cmd("DUMP")
            .arg(copy)
            .query_async(&mut raw)
            .await
            .unwrap();
        compared.push((key.clone(), original == again));
    }

    del_all(&mut raw, &all).await;
    del_all(&mut raw, &copies).await;
    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");

    let counts = result.expect("the export should run");
    assert_eq!(
        counts,
        TransferCounts {
            processed: 6,
            succeeded: 5,
            failed: 0
        }
    );
    assert_eq!(counts.skipped(), 1, "a vanished key is skipped, not failed");
    assert!(!part_left, "the .part file must be renamed away");
    let mut exported = lines
        .iter()
        .map(|(key, _, _)| key.clone())
        .collect::<Vec<_>>();
    exported.sort();
    let mut expected = all.clone();
    expected.sort();
    assert_eq!(exported, expected);
    for (key, _, ttl) in &lines {
        if *key == binary_value {
            // PTTL 的相对毫秒原样写进去，不换算、不归零
            assert!(*ttl > 590_000 && *ttl <= 600_000, "ttl {ttl}");
        } else {
            assert_eq!(*ttl, 0, "a persistent key exports ttl 0");
        }
    }
    for (_, _, restore) in &restored {
        assert!(
            restore.is_ok(),
            "RESTORE of an exported payload failed: {restore:?}"
        );
    }
    for (key, same) in compared {
        assert!(
            same,
            "{} did not survive the round trip",
            String::from_utf8_lossy(&key)
        );
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn a_cancelled_export_leaves_no_file_and_keeps_the_old_target() {
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let token = uuid::Uuid::new_v4();
    let key = format!("transfer:{token}:cancel");
    let dir = tempfile::tempdir().expect("temp dir");
    let fresh = dir.path().join("fresh.csv");
    let existing = dir.path().join("existing.csv");
    std::fs::write(&existing, "old contents").expect("seed old target");

    let result = async {
        execute_cli(&state, &opened.connection_id, &format!("SET {key} v"))
            .await
            .map_err(|err| err.to_string())?;
        let cancelled = Arc::new(AtomicBool::new(true));
        let mut ends = Vec::new();
        for target in [&fresh, &existing] {
            ends.push(
                export_keys_to_file(
                    &state,
                    &opened.connection_id,
                    scope(
                        vec![key.clone().into_bytes()],
                        vec![format!("transfer:{token}:*")],
                    ),
                    target,
                    &cancelled,
                    &mut (),
                )
                .await,
            );
        }
        Ok::<_, String>(ends)
    }
    .await;

    let _ = execute_cli(&state, &opened.connection_id, &format!("DEL {key}")).await;
    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");

    for end in result.expect("the export should run") {
        assert!(matches!(end, TransferEnd::Cancelled(_)), "got {end:?}");
    }
    assert!(!fresh.exists(), "a cancelled export must not leave a file");
    assert!(!part_path(&fresh).exists());
    assert!(!part_path(&existing).exists());
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        "old contents",
        "a cancelled export must not touch an existing target"
    );
}

/// 集群下导出的路由。
///
/// 模式路径每批 key 来自同一个主节点，`DUMP` + `PTTL` 整批打给它；显式列表没有落点，
/// 逐 key 按槽位路由。「文件里 key 都在」证明不了路由对——打错节点 redis-rs 会跟着
/// MOVED 转发，结果照样正确——所以断言服务端的 `rejected_calls` 不变。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn cluster_export_routes_every_dump_to_the_node_that_owns_the_key() {
    let state = AppState::default();
    let opened = open_connection(&state, cluster_config())
        .await
        .expect("cluster connection should open");
    let token = uuid::Uuid::new_v4();
    // 30 个 key 足以散布到三个主节点上
    let keys = (0..30)
        .map(|index| format!("transfer:cluster:{token}:{index}"))
        .collect::<Vec<_>>();
    let explicit = (0..10)
        .map(|index| format!("transfer:explicit:{token}:{index}"))
        .collect::<Vec<_>>();
    let dir = tempfile::tempdir().expect("temp dir");
    let by_pattern = dir.path().join("pattern.csv");
    let by_list = dir.path().join("list.csv");

    let result = async {
        for key in keys.iter().chain(&explicit) {
            execute_cli(
                &state,
                &opened.connection_id,
                &format!("SET {key} v PX 600000"),
            )
            .await
            .map_err(|err| format!("SET {key} failed: {err}"))?;
        }
        let before = rejected_dump_calls(&state, &opened.connection_id).await?;
        let pattern_counts = completed(
            export_keys_to_file(
                &state,
                &opened.connection_id,
                ExportScope {
                    keys: Vec::new(),
                    patterns: vec![format!("transfer:cluster:{token}:*")],
                    // 小 COUNT：多翻几页，每页每个节点各一批
                    scan_count: 10,
                },
                &by_pattern,
                &not_cancelled(),
                &mut (),
            )
            .await,
        );
        let list_counts = completed(
            export_keys_to_file(
                &state,
                &opened.connection_id,
                scope(
                    explicit
                        .iter()
                        .map(|key| key.clone().into_bytes())
                        .collect(),
                    Vec::new(),
                ),
                &by_list,
                &not_cancelled(),
                &mut (),
            )
            .await,
        );
        let rejected = rejected_dump_calls(&state, &opened.connection_id).await? - before;
        Ok::<_, String>((pattern_counts, list_counts, rejected))
    }
    .await;

    for key in keys.iter().chain(&explicit) {
        let _ = execute_cli(&state, &opened.connection_id, &format!("DEL {key}")).await;
    }
    close_connection(&state, &opened.connection_id)
        .await
        .expect("cluster connection should close");

    let (pattern_counts, list_counts, rejected) = result.expect("the cluster export should run");
    assert_eq!(pattern_counts.succeeded, 30);
    assert_eq!(pattern_counts.failed, 0);
    assert_eq!(list_counts.succeeded, 10);
    assert_eq!(read_export(&by_pattern).len(), 30);
    assert_eq!(read_export(&by_list).len(), 10);
    for (_, _, ttl) in read_export(&by_pattern) {
        assert!(ttl > 0, "the PTTL must come from the same node as the DUMP");
    }
    // 这一条才是路由的断言，上面几条在路由全错时也会通过
    assert_eq!(
        rejected, 0,
        "{rejected} DUMP/PTTL call(s) were sent to a node that does not own the slot and got MOVED"
    );
}

/// 集群各主节点上 `DUMP` 与 `PTTL` 被 MOVED 拒掉的累计次数（`INFO commandstats` 的
/// `rejected_calls`，Redis 7.0+）。理由见 `redis_phase5b.rs` 的 `rejected_del_calls`。
async fn rejected_dump_calls(state: &AppState, connection_id: &str) -> Result<u64, String> {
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
        for stat in ["cmdstat_dump", "cmdstat_pttl"] {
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

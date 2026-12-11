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
//! - 导入不覆盖时已存在的 key 记「已跳过」且原值不动，覆盖时整个换掉；失败带行号与服务端原文。
//! - 命令文件里的 `SELECT` 被拒、记一次失败，其余命令照跑，而且全部落在会话原本的 db。
//!
//! 这里直接驱动任务外壳下面的主体，断言它交回的结局与落盘的文件
//! （`export_keys_to_file` / `import_keys_from_file` / `import_commands_from_file`），进度出口传 `()`。
//! 经 `start_*` 入口把整个任务跑一遍的用例在 `tests/redis_task_runs.rs`。

use serial_test::serial;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tsubasa_redis_manager_lib::error::{AppError, CliRejection};
use tsubasa_redis_manager_lib::models::{ConnectionConfig, FailureReason, RedisValue, TaskFailure};
use tsubasa_redis_manager_lib::services::cli::SessionStateRule;
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::task::{
    export_keys_to_file, import_commands_from_file, import_keys_from_file, part_path, ExportScope,
    TransferCounts, TransferEnd,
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

/// 旁路的直连：造二进制的 key 与值、读回原始字节、查 TTL，不经过被测的功能路径。
async fn direct() -> redis::aio::MultiplexedConnection {
    direct_to(DB).await
}

/// 连到指定 db 的旁路直连：确认命令没有写进别的库。
async fn direct_to(db: i64) -> redis::aio::MultiplexedConnection {
    let client = redis::Client::open(format!(
        "redis://{}:{}/{db}",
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
    // 非 UTF-8 的 key 名从显式列表进来，不在模式里（模式路径见 `redis_binary_keys.rs`）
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

async fn dump_of(connection: &mut redis::aio::MultiplexedConnection, key: &[u8]) -> redis::Value {
    redis::cmd("DUMP")
        .arg(key)
        .query_async(connection)
        .await
        .expect("DUMP")
}

async fn pttl_of(connection: &mut redis::aio::MultiplexedConnection, key: &[u8]) -> i64 {
    redis::cmd("PTTL")
        .arg(key)
        .query_async(connection)
        .await
        .expect("PTTL")
}

async fn get_of(connection: &mut redis::aio::MultiplexedConnection, key: &[u8]) -> Option<Vec<u8>> {
    redis::cmd("GET")
        .arg(key)
        .query_async(connection)
        .await
        .expect("GET")
}

async fn run(
    connection: &mut redis::aio::MultiplexedConnection,
    command: &mut redis::Cmd,
) -> Result<(), String> {
    command
        .query_async::<redis::Value>(connection)
        .await
        .map(|_| ())
        .map_err(|err| err.to_string())
}

fn completed_with_reason(end: TransferEnd) -> (TransferCounts, Option<TaskFailure>) {
    match end {
        TransferEnd::Completed {
            counts,
            first_failure,
        } => (counts, first_failure),
        other => panic!("expected the transfer to complete, got {other:?}"),
    }
}

/// 导出 → 清空 → 导入：字节、类型、TTL 全部回来。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn export_then_import_restores_bytes_types_and_ttls() {
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let mut raw = direct().await;
    let token = uuid::Uuid::new_v4();
    let text = format!("transfer:{token}:text").into_bytes();
    let expiring = format!("transfer:{token}:expiring").into_bytes();
    let list = format!("transfer:{token}:list").into_bytes();
    let mut binary_key = b"transfer-bin-\xfe:".to_vec();
    binary_key.extend_from_slice(token.to_string().as_bytes());
    let all = vec![
        text.clone(),
        expiring.clone(),
        list.clone(),
        binary_key.clone(),
    ];
    let bytes: &[u8] = &[0, 255, 1, 254, b'\r', b'\n'];
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("round-trip.csv");

    let result = async {
        run(&mut raw, redis::cmd("SET").arg(&text).arg("值")).await?;
        run(
            &mut raw,
            redis::cmd("SET")
                .arg(&expiring)
                .arg(bytes)
                .arg("PX")
                .arg(600_000),
        )
        .await?;
        run(&mut raw, redis::cmd("RPUSH").arg(&list).arg("a").arg(bytes)).await?;
        run(&mut raw, redis::cmd("SET").arg(&binary_key).arg(bytes)).await?;
        let mut before = Vec::new();
        for key in &all {
            before.push(dump_of(&mut raw, key).await);
        }

        let exported = completed(
            export_keys_to_file(
                &state,
                &opened.connection_id,
                scope(
                    vec![binary_key.clone()],
                    vec![format!("transfer:{token}:*")],
                ),
                &file,
                &not_cancelled(),
                &mut (),
            )
            .await,
        );
        del_all(&mut raw, &all).await;

        let imported = completed(
            import_keys_from_file(
                &state,
                &opened.connection_id,
                &file,
                false,
                &not_cancelled(),
                &mut (),
            )
            .await,
        );
        let mut after = Vec::new();
        for key in &all {
            after.push(dump_of(&mut raw, key).await);
        }
        let ttl = pttl_of(&mut raw, &expiring).await;
        let persistent = pttl_of(&mut raw, &text).await;
        Ok::<_, String>((exported, imported, before, after, ttl, persistent))
    }
    .await;

    del_all(&mut raw, &all).await;
    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");

    let (exported, imported, before, after, ttl, persistent) =
        result.expect("the round trip should run");
    assert_eq!(exported.succeeded, 4);
    assert_eq!(
        imported,
        TransferCounts {
            processed: 4,
            succeeded: 4,
            failed: 0
        }
    );
    for ((key, before), after) in all.iter().zip(before).zip(after) {
        assert_eq!(
            before,
            after,
            "{} changed in the round trip",
            String::from_utf8_lossy(key)
        );
    }
    // RESTORE 收的是导出时的相对毫秒，导入之后从现在起重新计时
    assert!(ttl > 590_000 && ttl <= 600_000, "ttl {ttl}");
    assert_eq!(persistent, -1, "a persistent key must stay persistent");
}

#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn import_skips_existing_keys_unless_told_to_replace_them() {
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let mut raw = direct().await;
    let token = uuid::Uuid::new_v4();
    let kept = format!("transfer:{token}:kept").into_bytes();
    let missing = format!("transfer:{token}:missing").into_bytes();
    let all = vec![kept.clone(), missing.clone()];
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("replace.csv");

    let result = async {
        for key in &all {
            run(&mut raw, redis::cmd("SET").arg(key).arg("from-file")).await?;
        }
        completed(
            export_keys_to_file(
                &state,
                &opened.connection_id,
                scope(Vec::new(), vec![format!("transfer:{token}:*")]),
                &file,
                &not_cancelled(),
                &mut (),
            )
            .await,
        );
        // 导出之后：一个被改了，一个没了
        run(&mut raw, redis::cmd("SET").arg(&kept).arg("changed")).await?;
        run(&mut raw, redis::cmd("DEL").arg(&missing)).await?;

        let gentle = import_keys_from_file(
            &state,
            &opened.connection_id,
            &file,
            false,
            &not_cancelled(),
            &mut (),
        )
        .await;
        let after_gentle = (
            get_of(&mut raw, &kept).await,
            get_of(&mut raw, &missing).await,
        );
        let forceful = import_keys_from_file(
            &state,
            &opened.connection_id,
            &file,
            true,
            &not_cancelled(),
            &mut (),
        )
        .await;
        let after_forceful = get_of(&mut raw, &kept).await;
        Ok::<_, String>((gentle, after_gentle, forceful, after_forceful))
    }
    .await;

    del_all(&mut raw, &all).await;
    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");

    let (gentle, after_gentle, forceful, after_forceful) = result.expect("the imports should run");
    let (gentle, first_failure) = completed_with_reason(gentle);
    assert_eq!(
        gentle,
        TransferCounts {
            processed: 2,
            succeeded: 1,
            failed: 0
        }
    );
    assert_eq!(
        gentle.skipped(),
        1,
        "an existing key is skipped, not failed"
    );
    assert_eq!(first_failure, None);
    assert_eq!(
        after_gentle.0.as_deref(),
        Some(&b"changed"[..]),
        "without replace the existing value must stay"
    );
    assert_eq!(after_gentle.1.as_deref(), Some(&b"from-file"[..]));

    assert_eq!(
        completed(forceful),
        TransferCounts {
            processed: 2,
            succeeded: 2,
            failed: 0
        }
    );
    assert_eq!(
        after_forceful.as_deref(),
        Some(&b"from-file"[..]),
        "replace must overwrite"
    );
}

#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn import_failures_carry_the_line_number_and_the_server_reason() {
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let mut raw = direct().await;
    let token = uuid::Uuid::new_v4();
    let source = format!("transfer:{token}:source").into_bytes();
    let good = format!("transfer:{token}:good").into_bytes();
    let corrupt = format!("transfer:{token}:corrupt").into_bytes();
    let all = vec![source.clone(), good.clone(), corrupt.clone()];
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("broken.csv");
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };

    let result = async {
        run(&mut raw, redis::cmd("SET").arg(&source).arg("v")).await?;
        let payload: Vec<u8> = redis::cmd("DUMP")
            .arg(&source)
            .query_async(&mut raw)
            .await
            .map_err(|err| err.to_string())?;
        let mut broken = payload.clone();
        let last = broken.len() - 1;
        // 改坏校验和：跨版本导入时服务端回的是同一句话
        broken[last] ^= 0xff;
        let contents = format!(
            "{},{},0\n\n{},{},0\nzz,00,0\n",
            hex(&good),
            hex(&payload),
            hex(&corrupt),
            hex(&broken),
        );
        std::fs::write(&file, contents).map_err(|err| err.to_string())?;
        Ok::<_, String>(
            import_keys_from_file(
                &state,
                &opened.connection_id,
                &file,
                true,
                &not_cancelled(),
                &mut (),
            )
            .await,
        )
    }
    .await;

    let restored_good = get_of(&mut raw, &good).await;
    let restored_corrupt = get_of(&mut raw, &corrupt).await;
    del_all(&mut raw, &all).await;
    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");

    let (counts, first_failure) = completed_with_reason(result.expect("the import should run"));
    // 空行不算
    assert_eq!(
        counts,
        TransferCounts {
            processed: 3,
            succeeded: 1,
            failed: 2
        }
    );
    assert_eq!(restored_good.as_deref(), Some(&b"v"[..]));
    assert_eq!(restored_corrupt, None);
    // 行号 + 服务端原文（错误码按线上的拼法，不是 redis-rs 的 `ResponseError:`）
    assert_eq!(
        first_failure,
        Some(TaskFailure {
            line: Some(3),
            bytes: None,
            reason: FailureReason::Raw {
                text: "ERR DUMP payload version or checksum are wrong".into()
            },
        })
    );
}

/// 命令文件里夹一行 `SELECT 1`。
///
/// 它要是执行了，后面的命令就会悄悄写进 db1，而会话、侧栏、已打开的标签页都还以为在 db10。
/// 所以这一行必须被拒、记一次失败、摘要带上拒绝的原因，其余命令照跑；
/// 「照跑」还得落在会话原本的 db —— 另开一条 db1 的连接确认那边什么都没有。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn command_import_rejects_select_and_keeps_every_command_in_the_session_db() {
    const OTHER_DB: i64 = 1;
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let mut raw = direct().await;
    let mut other = direct_to(OTHER_DB).await;
    let token = uuid::Uuid::new_v4();
    let before = format!("transfer:{token}:before").into_bytes();
    let after = format!("transfer:{token}:after").into_bytes();
    let list = format!("transfer:{token}:list").into_bytes();
    let all = vec![before.clone(), after.clone(), list.clone()];
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("commands.txt");
    let contents = format!(
        "SET {} 1

SELECT {OTHER_DB}
SET {} 2
RPUSH {} a b
",
        String::from_utf8_lossy(&before),
        String::from_utf8_lossy(&after),
        String::from_utf8_lossy(&list),
    );
    std::fs::write(&file, contents).expect("write commands");

    let end = import_commands_from_file(
        &state,
        &opened.connection_id,
        &file,
        &not_cancelled(),
        &mut (),
    )
    .await;

    let mut in_session_db = Vec::new();
    let mut in_other_db = Vec::new();
    for key in &all {
        in_session_db.push(get_or_len(&mut raw, key).await);
        in_other_db.push(get_or_len(&mut other, key).await);
    }
    // 会话本身也还在原来的 db：再执行一条读命令，读到的是 db10 里的值
    let still_here = execute_cli(
        &state,
        &opened.connection_id,
        &format!("GET {}", String::from_utf8_lossy(&after)),
    )
    .await
    .map(|result| result.value);
    del_all(&mut raw, &all).await;
    del_all(&mut other, &all).await;
    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");

    let (counts, first_failure) = completed_with_reason(end);
    // 空行不算；SELECT 那一行记一次失败，没有「已跳过」
    assert_eq!(
        counts,
        TransferCounts {
            processed: 4,
            succeeded: 3,
            failed: 1
        }
    );
    let rejection = AppError::CliCommandRejected {
        command: "SELECT".into(),
        reason: CliRejection::SessionState(SessionStateRule::DbSwitch),
    }
    .payload();
    assert_eq!(rejection.code, "redis.cli_command_rejected");
    assert_eq!(
        first_failure,
        Some(TaskFailure {
            line: Some(3),
            bytes: None,
            reason: FailureReason::Error { error: rejection },
        }),
        "the summary should carry the line number and the rejection reason"
    );
    assert_eq!(
        in_session_db,
        vec![Some(1), Some(1), Some(2)],
        "every other command should run in the session's own db"
    );
    assert_eq!(
        in_other_db,
        vec![None, None, None],
        "nothing may land in db{OTHER_DB}"
    );
    assert!(
        matches!(&still_here, Ok(RedisValue::String(value)) if value == "2"),
        "the session should still read db{DB}: {still_here:?}"
    );
}

/// `MULTI` 被拦下之后，到 `EXEC` 为止的整块都计为失败、不执行：逐条照跑就把事务拆成了
/// 非原子的写入。块外的命令照常执行。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn command_import_rejects_a_transaction_block_as_a_whole() {
    let state = AppState::default();
    let opened = open_connection(&state, config())
        .await
        .expect("connection should open");
    let mut raw = direct().await;
    let token = uuid::Uuid::new_v4();
    let inside_a = format!("transfer:{token}:in-a").into_bytes();
    let inside_b = format!("transfer:{token}:in-b").into_bytes();
    let outside = format!("transfer:{token}:out").into_bytes();
    let all = vec![inside_a.clone(), inside_b.clone(), outside.clone()];
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("commands.txt");
    let contents = format!(
        "MULTI
SET {} 1
SET {} 1
exec
SET {} 1
",
        String::from_utf8_lossy(&inside_a),
        String::from_utf8_lossy(&inside_b),
        String::from_utf8_lossy(&outside),
    );
    std::fs::write(&file, contents).expect("write commands");

    let end = import_commands_from_file(
        &state,
        &opened.connection_id,
        &file,
        &not_cancelled(),
        &mut (),
    )
    .await;

    let mut present = Vec::new();
    for key in &all {
        present.push(get_or_len(&mut raw, key).await);
    }
    del_all(&mut raw, &all).await;
    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");

    let (counts, first_failure) = completed_with_reason(end);
    assert_eq!(
        counts,
        TransferCounts {
            processed: 5,
            succeeded: 1,
            failed: 4
        }
    );
    let rejection = AppError::CliCommandRejected {
        command: "MULTI".into(),
        reason: CliRejection::SessionState(SessionStateRule::Transaction),
    }
    .payload();
    assert_eq!(
        first_failure,
        Some(TaskFailure {
            line: Some(1),
            bytes: None,
            reason: FailureReason::Error { error: rejection },
        })
    );
    assert_eq!(
        present,
        vec![None, None, Some(1)],
        "only the command after EXEC may run"
    );
}

/// 字符串返回长度 1（只看在不在），list 返回长度；不存在是 `None`。
async fn get_or_len(connection: &mut redis::aio::MultiplexedConnection, key: &[u8]) -> Option<i64> {
    let kind: String = redis::cmd("TYPE")
        .arg(key)
        .query_async(connection)
        .await
        .expect("TYPE");
    match kind.as_str() {
        "none" => None,
        "list" => Some(
            redis::cmd("LLEN")
                .arg(key)
                .query_async(connection)
                .await
                .expect("LLEN"),
        ),
        _ => Some(1),
    }
}

/// 集群下导出与导入的路由。
///
/// 模式路径每批 key 来自同一个主节点，`DUMP` + `PTTL` 整批打给它；显式列表没有落点，
/// 逐 key 按槽位路由；导入逐行 `RESTORE`，按 key 的槽位路由。「文件里 key 都在」证明不了路由对——打错节点 redis-rs 会跟着
/// MOVED 转发，结果照样正确——所以断言服务端的 `rejected_calls` 不变。
#[tokio::test]
#[serial]
#[ignore = "requires VDS phase2 compose"]
async fn cluster_export_and_import_route_every_command_to_the_node_that_owns_the_key() {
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
        let before = rejected_transfer_calls(&state, &opened.connection_id).await?;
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
        // 导回去：逐行 RESTORE，按 key 的槽位路由，同样不该有一条被 MOVED
        for key in &keys {
            execute_cli(&state, &opened.connection_id, &format!("DEL {key}"))
                .await
                .map_err(|err| format!("DEL {key} failed: {err}"))?;
        }
        let imported = completed(
            import_keys_from_file(
                &state,
                &opened.connection_id,
                &by_pattern,
                false,
                &not_cancelled(),
                &mut (),
            )
            .await,
        );
        let rejected = rejected_transfer_calls(&state, &opened.connection_id).await? - before;
        Ok::<_, String>((pattern_counts, list_counts, imported, rejected))
    }
    .await;

    for key in keys.iter().chain(&explicit) {
        let _ = execute_cli(&state, &opened.connection_id, &format!("DEL {key}")).await;
    }
    close_connection(&state, &opened.connection_id)
        .await
        .expect("cluster connection should close");

    let (pattern_counts, list_counts, imported, rejected) =
        result.expect("the cluster export should run");
    assert_eq!(
        imported,
        TransferCounts {
            processed: 30,
            succeeded: 30,
            failed: 0
        }
    );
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
        "{rejected} DUMP/PTTL/RESTORE call(s) were sent to a node that does not own the slot and got MOVED"
    );
}

/// 集群各主节点上 `DUMP`、`PTTL` 与 `RESTORE` 被 MOVED 拒掉的累计次数（`INFO commandstats` 的
/// `rejected_calls`，Redis 7.0+）。理由见 `redis_phase5b.rs` 的 `rejected_del_calls`。
async fn rejected_transfer_calls(state: &AppState, connection_id: &str) -> Result<u64, String> {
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
        for stat in ["cmdstat_dump", "cmdstat_pttl", "cmdstat_restore"] {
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

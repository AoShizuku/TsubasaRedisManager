use super::batch::batch_patterns;
use super::context::{
    require_connection_name, require_session_runtime, spawn_task, TaskCancelToken, TaskCtx,
    TaskEventSink, TransferCounts,
};
use super::csv::{format_key_dump_csv_line, normalize_export_ttl_for_csv};
use super::failure::{own_error_reason, server_error_reason, unexpected_reply};
use super::scan::normalize_scan_count;
use super::scan_page::scan_page_with_nodes_for_connection;
use super::transfer::{
    finish_transfer_task, ReportProgress, TaskProgressReporter, TransferEnd, TransferTally,
};
use crate::error::{AppError, AppResult};
use crate::models::{FailureReason, TaskEventItem, TaskFailure, TaskNotice};
use crate::services::executor::{PipelineTarget, RedisExecutor};
use crate::services::redis_values;
use crate::state::AppState;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use tokio::io::AsyncWriteExt;

pub async fn start_export_keys_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    options: crate::models::ExportKeysTaskOptions,
) -> AppResult<crate::models::TaskStarted> {
    let explicit_keys = redis_values::decode_keys(&options.keys_base64)?;
    let patterns = batch_patterns(&options.patterns);
    if explicit_keys.is_empty() && patterns.is_empty() {
        return Err(AppError::TaskInvalidRequest(
            "Export requires keys or patterns".into(),
        ));
    }
    if options.output_path.trim().is_empty() {
        return Err(AppError::TaskInvalidRequest(
            "Export requires an output path".into(),
        ));
    }
    let connection_name = require_connection_name(state, &connection_id).await?;
    let scope = ExportScope {
        keys: explicit_keys,
        patterns,
        scan_count: normalize_scan_count(options.count),
    };
    let output_path = options.output_path;
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        "export_keys".into(),
        vec![TaskEventItem::File {
            path: output_path.clone(),
        }],
        move |ctx| run_export_keys_task(ctx, scope, output_path),
    )
    .await
}

async fn run_export_keys_task(ctx: TaskCtx, scope: ExportScope, output_path: String) {
    let end = export_keys_to_file(
        &ctx.state,
        &ctx.connection_id,
        scope,
        Path::new(&output_path),
        &ctx.cancel,
        &mut TaskProgressReporter(&ctx),
    )
    .await;
    let notice = match &end {
        TransferEnd::Completed {
            counts,
            first_failure,
        } => export_completed_notice(*counts, first_failure.clone()),
        _ => None,
    };
    finish_transfer_task(&ctx, end, notice, output_path).await;
}

/// 导出一次 pipeline 多少个 key（每个 key 一条 `DUMP` 一条 `PTTL`）。
///
/// 比 `BATCH_TTL_CHUNK` 小一个量级：那边回包是一串 integer，这里每格是整个 key 的
/// 序列化值，大小在发出去之前谁也不知道。一批的回包要整块进内存、还要在
/// `REDIS_RESPONSE_TIMEOUT` 之内传完，所以宁可多几次往返。
const EXPORT_CHUNK: usize = 100;

/// 导出的作用范围，`ExportKeysTaskOptions` 解析之后的样子。
pub struct ExportScope {
    /// 勾选来的显式列表，允许非 UTF-8。
    pub keys: Vec<Vec<u8>>,
    /// 已经过 `batch_patterns`：原样、非空。
    pub patterns: Vec<String>,
    pub scan_count: usize,
}

/// 一个 key 导出的结局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyDump {
    /// `ttl` 已经是 CSV 口径：毫秒，`0` 表示永不过期。
    Dumped { payload: Vec<u8>, ttl: i64 },
    /// 扫到时还在、`DUMP` 时已经不在了（过期或被删）。
    Missing,
    /// 那一格是服务端错误（ACL、`rename-command`）或读不出来，带原因。
    Failed(FailureReason),
}

/// 把一个 key 的 `DUMP` / `PTTL` 两格读成结局。
///
/// pipeline 开着 `ignore_errors`，被拒的是 `Value::ServerError` 那一格，不是整批失败；
/// 所以逐格判，一个 key 的失败不连累同批的别的 key。
fn key_dump_from_replies(dump: Option<&redis::Value>, pttl: Option<&redis::Value>) -> KeyDump {
    match (dump, pttl) {
        (Some(redis::Value::ServerError(error)), _) => KeyDump::Failed(server_error_reason(error)),
        (_, Some(redis::Value::ServerError(error))) => KeyDump::Failed(server_error_reason(error)),
        // `DUMP` 回 nil 或 `PTTL` 回 -2：key 在扫描与导出之间没了。两条命令之间
        // 也可能有别的客户端插进来，任一格说不在就是不在。
        (Some(redis::Value::Nil), _) | (_, Some(redis::Value::Int(-2))) => KeyDump::Missing,
        (Some(_), Some(_)) => {
            let Some(payload) = redis_values::optional_bytes(dump) else {
                return KeyDump::Failed(unexpected_reply("DUMP"));
            };
            let Some(ttl) = redis_values::optional_value::<i64>(pttl) else {
                return KeyDump::Failed(unexpected_reply("PTTL"));
            };
            match normalize_export_ttl_for_csv(ttl) {
                Ok(ttl) => KeyDump::Dumped { payload, ttl },
                Err(error) => KeyDump::Failed(own_error_reason(&error)),
            }
        }
        _ => KeyDump::Failed(unexpected_reply("DUMP")),
    }
}

fn dump_pipeline<K: AsRef<[u8]>>(keys: &[K]) -> redis::Pipeline {
    let mut pipeline = redis::pipe();
    for key in keys {
        pipeline.cmd("DUMP").arg(key.as_ref());
        pipeline.cmd("PTTL").arg(key.as_ref());
    }
    pipeline
}

/// `DUMP` + `PTTL` 一批 key。形状与 `apply_ttl_batch` 相同，取决于集群与落点：
///
/// - **单机**：整批一条 pipeline，落点被忽略。
/// - **集群 + 有落点**（分节点扫回来的一批）：整批一条 pipeline 打给该节点。
/// - **集群 + 没落点**（勾选来的显式列表跨槽位）：逐 key，每个 key 一条两格的
///   pipeline 按它的槽位路由。见 `doc/backend/cluster.md`「批量写：按节点整批或逐 key」。
///
/// 两格之间只是 pipeline，不是事务：`PTTL` 读到的是 `DUMP` 之后一瞬的剩余时间。
/// 连接层失败往上抛，由调用方把任务判失败；单格失败记在那个 key 上。
///
/// `pub` 是给 e2e 的，理由同 `delete_key_chunk`。
pub async fn dump_key_chunk<K: AsRef<[u8]>>(
    executor: &mut RedisExecutor,
    keys: &[K],
    node: Option<(&str, u16)>,
) -> AppResult<Vec<KeyDump>> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }

    if executor.is_cluster() && node.is_none() {
        let mut dumps = Vec::with_capacity(keys.len());
        for key in keys {
            let replies = executor
                .query_pipeline_raw(
                    dump_pipeline(std::slice::from_ref(key)),
                    PipelineTarget::Key(key.as_ref()),
                )
                .await?;
            dumps.push(key_dump_from_replies(replies.first(), replies.get(1)));
        }
        return Ok(dumps);
    }

    let target = match node {
        Some((host, port)) => PipelineTarget::Node {
            host: host.to_string(),
            port,
        },
        // 单机下落点被忽略，借第一个 key 只是为了满足类型
        None => PipelineTarget::Key(keys[0].as_ref()),
    };
    let replies = executor
        .query_pipeline_raw(dump_pipeline(keys), target)
        .await?;
    Ok((0..keys.len())
        .map(|index| key_dump_from_replies(replies.get(2 * index), replies.get(2 * index + 1)))
        .collect())
}

pub async fn dump_keys_for_connection<K: AsRef<[u8]>>(
    state: &AppState,
    connection_id: &str,
    keys: &[K],
    node: Option<(&str, u16)>,
) -> AppResult<Vec<KeyDump>> {
    let runtime = require_session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    dump_key_chunk(&mut executor, keys, node).await
}

/// 导出写的临时文件：边扫边写到 `<目标>.part`，完成才改名成目标。
///
/// 取消或失败时删掉 `.part`：取消的导出不留文件，目标路径上原有的文件在改名之前
/// 一直原样不动。不把行攒在内存里最后一次写出：那样内存随 key 数线性涨。
pub struct PartFile {
    part: PathBuf,
    target: PathBuf,
    writer: tokio::io::BufWriter<tokio::fs::File>,
}

pub fn part_path(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

impl PartFile {
    pub async fn create(target: &Path) -> std::io::Result<Self> {
        let part = part_path(target);
        let file = tokio::fs::File::create(&part).await?;
        Ok(Self {
            part,
            target: target.to_path_buf(),
            writer: tokio::io::BufWriter::new(file),
        })
    }

    /// 写一行，行尾补 `\n`。导入逐行读，最后一行有没有换行都一样。
    pub async fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        self.writer.write_all(line.as_bytes()).await?;
        self.writer.write_all(b"\n").await
    }

    /// 落盘并改名成目标文件。失败时同样删掉 `.part`。
    pub async fn commit(self) -> std::io::Result<()> {
        let Self {
            part,
            target,
            mut writer,
        } = self;
        let flushed = writer.flush().await;
        // 先关掉句柄再改名：Windows 上改名一个还开着的文件可能被拒
        drop(writer);
        let result = match flushed {
            Ok(()) => tokio::fs::rename(&part, &target).await,
            Err(error) => Err(error),
        };
        if result.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        result
    }

    pub async fn discard(self) {
        let Self { part, writer, .. } = self;
        drop(writer);
        let _ = tokio::fs::remove_file(&part).await;
    }
}

enum ExportStop {
    Finished,
    Cancelled,
}

/// 导出的主体：显式列表在前、模式在后，逐批 `DUMP` + `PTTL`、逐行写进 `.part`。
///
/// 模式路径与批量删除 / 批量 TTL 是同一条：`scan_page_with_nodes_for_connection`
/// 分节点扫、**落点一路留住**，每批按落点整批 pipeline。
///
/// 与任务外壳分开、`pub`：e2e 直接驱动主体，断言它交回的结局（计数、第一条失败）与落盘的文件。
/// 进度经 `progress` 交给调用方，任务里它经 `TaskEventSink` 发事件。
pub async fn export_keys_to_file(
    state: &AppState,
    connection_id: &str,
    scope: ExportScope,
    output_path: &Path,
    cancel: &TaskCancelToken,
    progress: &mut impl ReportProgress,
) -> TransferEnd {
    let mut file = match PartFile::create(output_path).await {
        Ok(file) => file,
        Err(error) => return TransferEnd::Failed(AppError::NativeFailed(error.to_string())),
    };
    let mut tally = TransferTally::default();
    let stop = export_scope_into(
        state,
        connection_id,
        scope,
        &mut file,
        cancel,
        &mut tally,
        progress,
    )
    .await;
    match stop {
        Err(error) => {
            file.discard().await;
            TransferEnd::Failed(error)
        }
        Ok(ExportStop::Cancelled) => {
            file.discard().await;
            TransferEnd::Cancelled(tally.counts)
        }
        Ok(ExportStop::Finished) => {
            // 扫完之后、把 `.part` 改名成目标文件之前最后查一次取消：取消的导出不留文件，
            // 目标路径上原有的文件也原样不动。见 `doc/backend/tasks.md`「边扫边写，完成才落地」。
            if cancel.load(Ordering::SeqCst) {
                file.discard().await;
                return TransferEnd::Cancelled(tally.counts);
            }
            match file.commit().await {
                Ok(()) => TransferEnd::Completed {
                    counts: tally.counts,
                    first_failure: tally.first_failure,
                },
                Err(error) => TransferEnd::Failed(AppError::NativeFailed(error.to_string())),
            }
        }
    }
}

async fn export_scope_into(
    state: &AppState,
    connection_id: &str,
    scope: ExportScope,
    file: &mut PartFile,
    cancel: &TaskCancelToken,
    tally: &mut TransferTally,
    progress: &mut impl ReportProgress,
) -> AppResult<ExportStop> {
    // 勾选来的显式列表。集群下它跨槽位，没有统一落点 —— 传 `None`，
    // `dump_key_chunk` 据此退化成逐 key。
    for chunk in scope.keys.chunks(EXPORT_CHUNK) {
        if cancel.load(Ordering::SeqCst) {
            return Ok(ExportStop::Cancelled);
        }
        export_chunk(state, connection_id, file, chunk, None, tally).await?;
        progress.report(tally.counts).await;
    }

    for pattern in &scope.patterns {
        let mut cursor = "0".to_string();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Ok(ExportStop::Cancelled);
            }
            let page = scan_page_with_nodes_for_connection(
                state,
                connection_id,
                &cursor,
                Some(pattern),
                scope.scan_count,
            )
            .await?;
            for batch in &page.batches {
                // 集群下这一批全部来自同一个节点，整批 pipeline 打给它是安全的。
                let node = batch
                    .node
                    .as_ref()
                    .map(|(host, port)| (host.as_str(), *port));
                for chunk in batch.keys.chunks(EXPORT_CHUNK) {
                    if cancel.load(Ordering::SeqCst) {
                        return Ok(ExportStop::Cancelled);
                    }
                    export_chunk(state, connection_id, file, chunk, node, tally).await?;
                    progress.report(tally.counts).await;
                }
            }
            cursor = page.cursor;
            if cursor == "0" {
                break;
            }
        }
    }
    Ok(ExportStop::Finished)
}

async fn export_chunk<K: AsRef<[u8]>>(
    state: &AppState,
    connection_id: &str,
    file: &mut PartFile,
    keys: &[K],
    node: Option<(&str, u16)>,
    tally: &mut TransferTally,
) -> AppResult<()> {
    let dumps = dump_keys_for_connection(state, connection_id, keys, node).await?;
    for (key, dump) in keys.iter().zip(dumps) {
        match dump {
            KeyDump::Dumped { payload, ttl } => {
                file.write_line(&format_key_dump_csv_line(key.as_ref(), &payload, ttl))
                    .await
                    .map_err(|error| AppError::NativeFailed(error.to_string()))?;
                tally.succeed();
            }
            // 按模式导出时 key 在 SCAN 与 DUMP 之间过期是常态，记失败会吓人：
            // 用户想要的是「导出现在还在的 key」，这件事已经做到了。
            KeyDump::Missing => tally.skip(),
            KeyDump::Failed(reason) => tally.fail(|| TaskFailure {
                line: None,
                bytes: None,
                reason,
            }),
        }
    }
    Ok(())
}

/// 导出完成的摘要：有跳过（key 已经不在了）或失败时才带。**「已跳过」必须说出来**：导出 100 个看到
/// 「成功 87」，会让人以为漏了 13 个 —— 与批量 TTL 的「未变更」同一个理由
/// （`batch_ttl_completed_notice`，`doc/backend/tasks.md`「导出与导入：已跳过是第三态」）。
fn export_completed_notice(
    counts: TransferCounts,
    first_failure: Option<TaskFailure>,
) -> Option<TaskNotice> {
    let skipped = counts.skipped();
    (skipped > 0 || counts.failed > 0).then(|| TaskNotice::Exported {
        succeeded: counts.succeeded,
        skipped,
        failed: counts.failed,
        first_failure: first_failure.filter(|_| counts.failed > 0),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        export_completed_notice, export_keys_to_file, key_dump_from_replies, part_path,
        ExportScope, KeyDump, PartFile,
    };
    use crate::models::{ExportKeysTaskOptions, FailureReason, TaskFailure, TaskNotice};
    use crate::services::task::batch::batch_patterns;
    use crate::services::task::context::TransferCounts;
    use crate::services::task::csv::format_key_dump_csv_line;
    use crate::services::task::test_support::raw;
    use crate::services::task::transfer::TransferEnd;
    use crate::state::AppState;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    fn bulk(bytes: &[u8]) -> redis::Value {
        redis::Value::BulkString(bytes.to_vec())
    }

    /// `ServerError` 的内部表示是 crate 私有的，借解析器从 RESP 字节造一格。
    fn server_error(line: &str) -> redis::Value {
        redis::parse_redis_value(format!("-{line}\r\n").as_bytes()).unwrap()
    }

    #[test]
    fn key_dump_maps_persistent_ttl_to_zero_and_keeps_millisecond_ttls() {
        assert_eq!(
            key_dump_from_replies(Some(&bulk(&[0, 1, 2, 255])), Some(&redis::Value::Int(-1))),
            KeyDump::Dumped {
                payload: vec![0, 1, 2, 255],
                ttl: 0
            }
        );
        assert_eq!(
            key_dump_from_replies(Some(&bulk(&[7])), Some(&redis::Value::Int(1500))),
            KeyDump::Dumped {
                payload: vec![7],
                ttl: 1500
            }
        );
        assert_eq!(
            format_key_dump_csv_line(b"user:1", &[0, 1, 2, 255], 0),
            "757365723a31,000102ff,0"
        );
    }

    #[test]
    fn key_dump_reads_a_vanished_key_as_missing_from_either_cell() {
        // DUMP 回 nil、PTTL 回 -2，或者两格之间别的客户端删掉了它：任一格说不在就是不在
        assert_eq!(
            key_dump_from_replies(Some(&redis::Value::Nil), Some(&redis::Value::Int(-2))),
            KeyDump::Missing
        );
        assert_eq!(
            key_dump_from_replies(Some(&bulk(&[1])), Some(&redis::Value::Int(-2))),
            KeyDump::Missing
        );
        assert_eq!(
            key_dump_from_replies(Some(&redis::Value::Nil), Some(&redis::Value::Int(500))),
            KeyDump::Missing
        );
    }

    #[test]
    fn key_dump_fails_one_key_with_the_server_reason_and_rejects_odd_ttls() {
        assert_eq!(
            key_dump_from_replies(
                Some(&server_error(
                    "NOPERM this user has no permissions to run the 'dump' command"
                )),
                Some(&redis::Value::Int(-1)),
            ),
            // 服务端原文：错误码按线上的拼法（不是 redis-rs 的 `NoPerm:`）
            KeyDump::Failed(raw(
                "NOPERM this user has no permissions to run the 'dump' command"
            ))
        );
        assert_eq!(
            key_dump_from_replies(
                Some(&server_error("ERR DUMP is disabled")),
                Some(&redis::Value::Int(-1)),
            ),
            KeyDump::Failed(raw("ERR DUMP is disabled"))
        );
        assert!(matches!(
            key_dump_from_replies(Some(&bulk(&[1])), Some(&redis::Value::Int(-42))),
            KeyDump::Failed(FailureReason::Error { error }) if error.code == "redis.task_invalid_request"
        ));
        // 少了一格（回包形状不对）不能当成成功
        assert!(matches!(
            key_dump_from_replies(Some(&bulk(&[1])), None),
            KeyDump::Failed(FailureReason::Error { error }) if error.code == "redis.command_failed"
        ));
    }

    #[test]
    fn part_path_appends_a_suffix_to_the_full_file_name() {
        assert_eq!(
            part_path(std::path::Path::new("D:/backup/dump.csv")),
            std::path::PathBuf::from("D:/backup/dump.csv.part")
        );
    }

    #[tokio::test]
    async fn part_file_commit_renames_and_replaces_an_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dump.csv");
        std::fs::write(&target, "old").unwrap();

        let mut file = PartFile::create(&target).await.unwrap();
        file.write_line("a,b,0").await.unwrap();
        file.write_line("c,d,5").await.unwrap();
        // 改名之前目标文件原样不动
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
        assert!(part_path(&target).exists());

        file.commit().await.unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a,b,0\nc,d,5\n");
        assert!(!part_path(&target).exists());
    }

    #[tokio::test]
    async fn part_file_discard_leaves_no_file_and_keeps_the_old_target() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = dir.path().join("fresh.csv");
        let mut file = PartFile::create(&fresh).await.unwrap();
        file.write_line("a,b,0").await.unwrap();
        file.discard().await;
        assert!(!fresh.exists());
        assert!(!part_path(&fresh).exists());

        let existing = dir.path().join("existing.csv");
        std::fs::write(&existing, "old").unwrap();
        let file = PartFile::create(&existing).await.unwrap();
        file.discard().await;
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "old");
        assert!(!part_path(&existing).exists());
    }

    #[test]
    fn export_completed_notice_spells_out_skipped_and_failed_keys() {
        let clean = TransferCounts {
            processed: 3,
            succeeded: 3,
            failed: 0,
        };
        assert_eq!(export_completed_notice(clean, None), None);

        let vanished = TransferCounts {
            processed: 10,
            succeeded: 8,
            failed: 0,
        };
        assert_eq!(
            export_completed_notice(vanished, None),
            Some(TaskNotice::Exported {
                succeeded: 8,
                skipped: 2,
                failed: 0,
                first_failure: None,
            })
        );

        let mixed = TransferCounts {
            processed: 6,
            succeeded: 3,
            failed: 2,
        };
        let first = TaskFailure {
            line: None,
            bytes: None,
            reason: raw("NOPERM no dump"),
        };
        let notice = export_completed_notice(mixed, Some(first.clone())).unwrap();
        assert_eq!(
            notice,
            TaskNotice::Exported {
                succeeded: 3,
                skipped: 1,
                failed: 2,
                first_failure: Some(first),
            }
        );
        assert_eq!(
            notice.fallback(),
            "Exported 3 keys, 1 skipped (no longer exist), 2 failed: NOPERM no dump"
        );
    }

    /// 扫完之后、改名之前到的取消：不留文件，原有的目标不动。空范围不碰连接，扫描一步就完。
    #[tokio::test]
    async fn a_cancel_after_the_scan_still_skips_the_rename() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("existing.csv");
        std::fs::write(&existing, "old").unwrap();
        let empty = || ExportScope {
            keys: vec![],
            patterns: vec![],
            scan_count: 10,
        };
        let state = AppState::default();

        let cancelled = Arc::new(AtomicBool::new(true));
        let end =
            export_keys_to_file(&state, "none", empty(), &existing, &cancelled, &mut ()).await;
        assert!(matches!(end, TransferEnd::Cancelled(_)), "{end:?}");
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "old");
        assert!(!part_path(&existing).exists());

        let running = Arc::new(AtomicBool::new(false));
        let end = export_keys_to_file(&state, "none", empty(), &existing, &running, &mut ()).await;
        assert!(matches!(end, TransferEnd::Completed { .. }), "{end:?}");
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "");
    }

    #[test]
    fn deserializes_export_keys_task_options_with_camel_case_payloads() {
        let options: ExportKeysTaskOptions = serde_json::from_value(serde_json::json!({
            "keysBase64": ["dXNlcjox"],
            "patterns": ["cache:*", "  "],
            "outputPath": "D:\\dump.csv",
            "count": 500
        }))
        .unwrap();

        assert_eq!(options.output_path, "D:\\dump.csv");
        assert_eq!(options.keys_base64, vec!["dXNlcjox".to_string()]);
        assert_eq!(options.count, Some(500));
        // 与批量任务同一条模式路径：原样、空的丢掉
        assert_eq!(
            batch_patterns(&options.patterns),
            vec!["cache:*".to_string()]
        );

        // count 可省略；patterns 与 keysBase64 一样必须给出（可以是空数组）
        let minimal: ExportKeysTaskOptions = serde_json::from_value(serde_json::json!({
            "keysBase64": [],
            "patterns": ["user:*"],
            "outputPath": "dump.csv"
        }))
        .unwrap();
        assert_eq!(minimal.count, None);
        assert!(
            serde_json::from_value::<ExportKeysTaskOptions>(serde_json::json!({
                "keysBase64": [],
                "outputPath": "dump.csv"
            }))
            .is_err()
        );
    }
}

use super::context::{
    require_connection_name, require_session_runtime, spawn_task, TaskCancelToken, TaskCtx,
    TaskEventSink, TransferCounts,
};
use super::failure::redis_error_reason;
use super::registry::snapshot;
use super::transfer::ReportProgress;
use crate::error::{AppError, AppResult};
use crate::models::{TaskEventItem, TaskFailure, TaskNotice, TaskStatus};
use crate::services::{redis_values, values};
use crate::state::AppState;
use std::sync::atomic::Ordering;

/* ── 位图全量计数 ─────────────────────────────────────── */

/// 位图全量计数（`bitcount`）：1 MiB 一块 `BITCOUNT key start end`，逐块发、可取消、报进度。
///
/// 值的长度在启动时 `STRLEN` 一次定下：类型不对（`WRONGTYPE`）在这里就报给调用方，不注册任务。
/// 只读会话照常可用。不超过 1 MiB 的值有一条命令的 `redis_bitcount`，前端只对更大的值启动它。
/// 进度口径见 doc/backend/tasks.md「位图计数：块是单位」。
pub async fn start_bitcount_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    key: Vec<u8>,
) -> AppResult<crate::models::TaskStarted> {
    let connection_name = require_connection_name(state, &connection_id).await?;
    let bytes = {
        let runtime = require_session_runtime(state, &connection_id).await?;
        let mut executor = runtime.executor.lock().await;
        let mut command = redis::cmd("STRLEN");
        command.arg(&key);
        let value = executor.query_raw(command).await?;
        redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0)
    };
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        "bitcount".into(),
        vec![],
        move |ctx| run_bitcount_task(ctx, key, bytes),
    )
    .await
}

async fn run_bitcount_task(ctx: TaskCtx, key: Vec<u8>, bytes: u64) {
    let total = values::byte_chunks(0, bytes, values::BITMAP_CHUNK_BYTES).len() as u64;
    let end = count_bits_in_chunks(
        &ctx.state,
        &ctx.connection_id,
        &key,
        bytes,
        &ctx.cancel,
        &mut ChunkProgressReporter { ctx: &ctx, total },
    )
    .await;
    match end {
        BitCountEnd::Cancelled(_) => ctx.emit_cancelled().await,
        BitCountEnd::Failed(error) => ctx.fail(&error).await,
        BitCountEnd::Completed {
            ones,
            bytes,
            counts,
            first_failure,
        } => {
            let notice = bitcount_completed_notice(counts, first_failure);
            ctx.finish(notice, vec![TaskEventItem::BitCount { ones, bytes }])
                .await;
        }
    }
}

/// 分块计数的结局。任务外壳据此发事件；直接驱动主体的 e2e 看它。
#[derive(Debug)]
pub enum BitCountEnd {
    /// `ones` 是计数成功的块之和；有块失败时它只是下界，`counts.failed` 说明少了几块。
    Completed {
        ones: u64,
        bytes: u64,
        counts: TransferCounts,
        first_failure: Option<TaskFailure>,
    },
    Cancelled(TransferCounts),
    Failed(AppError),
}

/// 计数的主体。`bytes` 是启动时 `STRLEN` 定下的长度，块按它切（`values::byte_chunks`）。
///
/// - 每块单独借一次连接：块与块之间交互命令可以插队，一块 1 MiB 的 `BITCOUNT` 是毫秒级。
/// - 服务端拒了这一块（带错误码）记一次失败、接着数下一块；没有错误码（断线、超时）
///   后面每块都会一样失败，直接判失败，同 `classify_restore_error`。
/// - 分块不是原子的：计数期间别人的写入可能只计入一部分。值被写短了，越界的块
///   `BITCOUNT` 回 0，不算失败。
///
/// 与任务外壳分开、`pub`，理由同 `export_keys_to_file`。
pub async fn count_bits_in_chunks(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    bytes: u64,
    cancel: &TaskCancelToken,
    progress: &mut impl ReportProgress,
) -> BitCountEnd {
    let key = key.as_ref();
    let mut counts = TransferCounts::default();
    let mut ones = 0_u64;
    let mut first_failure = None;
    for (start, end) in values::byte_chunks(0, bytes, values::BITMAP_CHUNK_BYTES) {
        if cancel.load(Ordering::SeqCst) {
            return BitCountEnd::Cancelled(counts);
        }
        let runtime = match require_session_runtime(state, connection_id).await {
            Ok(runtime) => runtime,
            Err(error) => return BitCountEnd::Failed(error),
        };
        let mut command = redis::cmd("BITCOUNT");
        command.arg(key).arg(start).arg(end);
        let reply = {
            let mut executor = runtime.executor.lock().await;
            executor.query_raw_detailed(command).await
        };
        match reply {
            Ok(value) => {
                counts.succeed();
                ones += redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0);
            }
            Err(error) if error.code().is_some() => {
                counts.fail();
                if first_failure.is_none() {
                    first_failure = Some(TaskFailure {
                        line: None,
                        bytes: Some([start, end]),
                        reason: redis_error_reason(&error),
                    });
                }
            }
            Err(error) => return BitCountEnd::Failed(AppError::from_redis("BITCOUNT", &error)),
        }
        progress.report(counts).await;
    }
    BitCountEnd::Completed {
        ones,
        bytes,
        counts,
        first_failure,
    }
}

/// 有块失败时的摘要；全部成功为空。
fn bitcount_completed_notice(
    counts: TransferCounts,
    first_failure: Option<TaskFailure>,
) -> Option<TaskNotice> {
    (counts.failed > 0).then_some(TaskNotice::BitCountIncomplete {
        failed: counts.failed,
        chunks: counts.processed,
        first_failure,
    })
}

/// 分块任务的进度出口：块数事先知道，所以带 `total`（`mark_task_counts` 恒写空）。
struct ChunkProgressReporter<'a> {
    ctx: &'a TaskCtx,
    total: u64,
}

impl ReportProgress for ChunkProgressReporter<'_> {
    async fn report(&mut self, counts: TransferCounts) {
        let snapshot = {
            let mut tasks = self.ctx.state.tasks.lock().await;
            let Some(record) = tasks.get_mut(&self.ctx.task_id) else {
                return;
            };
            // 终态与取消态不被还在飞的一块复活，同 `mark_task_counts`
            if !matches!(record.status, TaskStatus::Started | TaskStatus::Progress) {
                return;
            }
            record.status = TaskStatus::Progress;
            record.processed = counts.processed;
            record.succeeded = counts.succeeded;
            record.failed = counts.failed;
            record.total = Some(self.total);
            snapshot(record)
        };
        self.ctx.emit(&snapshot, vec![]);
    }
}

use super::context::{
    ensure_session_writable, require_connection_name, spawn_task, TaskCancelToken, TaskCtx,
    TaskEventSink, TransferCounts,
};
use super::csv::{parse_key_dump_csv_line, KeyDumpCsvRow};
use super::failure::{own_error_reason, redis_error_reason};
use super::transfer::{
    finish_transfer_task, ReportProgress, TaskProgressReporter, TransferEnd, TransferTally,
};
use crate::error::{AppError, AppResult};
use crate::models::{FailureReason, TaskEventItem, TaskFailure, TaskNotice};
use crate::services::connection;
use crate::state::AppState;
use std::path::Path;
use std::sync::atomic::Ordering;
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Debug, Clone, PartialEq, Eq)]
enum CommandImportLineAction {
    Skip,
    Execute(String),
}

fn command_import_line_action(line: &str) -> CommandImportLineAction {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        CommandImportLineAction::Skip
    } else {
        CommandImportLineAction::Execute(trimmed.to_string())
    }
}

/// 命令文件里失败的那一行：行号 + 错误的句子。不带 detail，不回显命令原文。
fn command_import_failure_summary(line_number: u64, error: &AppError) -> TaskFailure {
    line_failure(line_number, own_error_reason(error))
}

fn command_import_skipped_in_transaction_summary(line_number: u64) -> TaskFailure {
    line_failure(line_number, FailureReason::SkippedInTransaction)
}

fn line_failure(line_number: u64, reason: FailureReason) -> TaskFailure {
    TaskFailure {
        line: Some(line_number),
        bytes: None,
        reason,
    }
}

/// 被拦下的是 `MULTI` 本身（`WATCH` 被拒不开事务块）。
fn opens_transaction(error: &AppError) -> bool {
    matches!(
        error,
        AppError::CliCommandRejected { command, .. } if command == "MULTI"
    )
}

fn closes_transaction(command_line: &str) -> bool {
    crate::services::cli::parse_cli(command_line)
        .ok()
        .and_then(|args| args.into_iter().next())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("EXEC") || name.eq_ignore_ascii_case("DISCARD")
        })
}

fn command_import_completed_notice(
    failed: u64,
    first_failure: Option<TaskFailure>,
) -> Option<TaskNotice> {
    (failed > 0).then_some(TaskNotice::ImportedCommands {
        failed,
        first_failure,
    })
}

pub async fn start_import_keys_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    options: crate::models::ImportKeysTaskOptions,
) -> AppResult<crate::models::TaskStarted> {
    let crate::models::ImportKeysTaskOptions { file_path, replace } = options;
    if file_path.trim().is_empty() {
        return Err(AppError::TaskInvalidRequest(
            "Import requires a file path".into(),
        ));
    }
    ensure_session_writable(state, &connection_id, "RESTORE").await?;
    let connection_name = require_connection_name(state, &connection_id).await?;
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        "import_keys".into(),
        vec![TaskEventItem::File {
            path: file_path.clone(),
        }],
        move |ctx| run_import_keys_task(ctx, file_path, replace),
    )
    .await
}

pub async fn start_import_commands_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    file_path: String,
) -> AppResult<crate::models::TaskStarted> {
    ensure_session_writable(state, &connection_id, "COMMAND FILE IMPORT").await?;
    let connection_name = require_connection_name(state, &connection_id).await?;
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        "import_commands".into(),
        vec![TaskEventItem::File {
            path: file_path.clone(),
        }],
        move |ctx| run_import_commands_task(ctx, file_path),
    )
    .await
}

async fn run_import_keys_task(ctx: TaskCtx, file_path: String, replace: bool) {
    let end = import_keys_from_file(
        &ctx.state,
        &ctx.connection_id,
        Path::new(&file_path),
        replace,
        &ctx.cancel,
        &mut TaskProgressReporter(&ctx),
    )
    .await;
    let notice = match &end {
        TransferEnd::Completed {
            counts,
            first_failure,
        } => import_completed_notice(*counts, first_failure.clone()),
        _ => None,
    };
    finish_transfer_task(&ctx, end, notice, file_path).await;
}

/// 一行 `RESTORE` 的结局。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestoreOutcome {
    Restored,
    /// 不覆盖时目标已存在：第三态「已跳过」。
    AlreadyExists,
}

/// `RESTORE` 报错之后怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestoreErrorClass {
    /// `BUSYKEY` 且没开覆盖：跳过，不是失败。
    AlreadyExists,
    /// 服务端拒了这一行（payload 版本不对、ACL、类型不认）：记这一行失败，接着导下一行。
    Row,
    /// 没有服务端错误码 —— 断线、超时：后面每一行都会一样失败，而且每行都要等满超时，
    /// 任务直接判失败。
    Fatal,
}

fn classify_restore_error(code: Option<&str>, replace: bool) -> RestoreErrorClass {
    match code {
        Some("BUSYKEY") if !replace => RestoreErrorClass::AlreadyExists,
        Some(_) => RestoreErrorClass::Row,
        None => RestoreErrorClass::Fatal,
    }
}

/// 恢复一行。外层 `Err` 是要中止任务的错误，内层 `Err` 是这一行的失败原因。
///
/// 不带 `REPLACE` 时目标已存在，服务端回 `BUSYKEY`，按错误码认（`classify_restore_error`）。
/// TTL 是导出时的相对毫秒，原样交给 `RESTORE`，`0` 是永不过期。
async fn restore_row(
    state: &AppState,
    connection_id: &str,
    row: &KeyDumpCsvRow,
    replace: bool,
) -> AppResult<Result<RestoreOutcome, FailureReason>> {
    let runtime = connection::writable_runtime(state, connection_id, "RESTORE").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("RESTORE");
    command.arg(&row.key).arg(row.ttl).arg(&row.payload);
    if replace {
        command.arg("REPLACE");
    }
    match executor.query_raw_detailed(command).await {
        Ok(_) => Ok(Ok(RestoreOutcome::Restored)),
        Err(error) => match classify_restore_error(error.code(), replace) {
            RestoreErrorClass::AlreadyExists => Ok(Ok(RestoreOutcome::AlreadyExists)),
            RestoreErrorClass::Row => Ok(Err(redis_error_reason(&error))),
            RestoreErrorClass::Fatal => Err(AppError::from_redis("RESTORE", &error)),
        },
    }
}

/// 导入一行失败的摘要：行号 + 原因，与 `command_import_failure_summary` 同一个形状。
fn import_failure_summary(line_number: u64, reason: FailureReason) -> TaskFailure {
    line_failure(line_number, reason)
}

/// 导入的主体：逐行读（`BufReader`，不把整个文件读进内存），一行一条 `RESTORE`。
///
/// 空行跳过、不计数。行格式错与服务端拒绝都记这一行失败、接着导；摘要里第一条失败带行号
/// 与原因 —— 跨版本导入最常见的 `DUMP payload version or checksum are wrong` 只有原文说得清。
/// 取消时已经恢复的 key 留在库里：`RESTORE` 没有撤销。
///
/// 与任务外壳分开、`pub`，理由同 `export_keys_to_file`。
pub async fn import_keys_from_file(
    state: &AppState,
    connection_id: &str,
    file_path: &Path,
    replace: bool,
    cancel: &TaskCancelToken,
    progress: &mut impl ReportProgress,
) -> TransferEnd {
    let file = match tokio::fs::File::open(file_path).await {
        Ok(file) => file,
        Err(error) => return TransferEnd::Failed(AppError::NativeFailed(error.to_string())),
    };
    let mut lines = BufReader::new(file).lines();
    let mut tally = TransferTally::default();
    let mut line_number = 0_u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return TransferEnd::Cancelled(tally.counts);
        }
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(error) => return TransferEnd::Failed(AppError::NativeFailed(error.to_string())),
        };
        line_number += 1;
        if line.trim().is_empty() {
            continue;
        }
        match parse_key_dump_csv_line(&line) {
            Err(error) => {
                tally.fail(|| import_failure_summary(line_number, own_error_reason(&error)))
            }
            Ok(row) => match restore_row(state, connection_id, &row, replace).await {
                Err(error) => return TransferEnd::Failed(error),
                Ok(Ok(RestoreOutcome::Restored)) => tally.succeed(),
                Ok(Ok(RestoreOutcome::AlreadyExists)) => tally.skip(),
                Ok(Err(reason)) => tally.fail(|| import_failure_summary(line_number, reason)),
            },
        }
        progress.report(tally.counts).await;
    }
    TransferEnd::Completed {
        counts: tally.counts,
        first_failure: tally.first_failure,
    }
}

/// 导入完成的摘要：有跳过（不覆盖、目标已存在）或失败时才带。
fn import_completed_notice(
    counts: TransferCounts,
    first_failure: Option<TaskFailure>,
) -> Option<TaskNotice> {
    let skipped = counts.skipped();
    (skipped > 0 || counts.failed > 0).then(|| TaskNotice::ImportedKeys {
        succeeded: counts.succeeded,
        skipped,
        failed: counts.failed,
        first_failure: first_failure.filter(|_| counts.failed > 0),
    })
}

async fn run_import_commands_task(ctx: TaskCtx, file_path: String) {
    let end = import_commands_from_file(
        &ctx.state,
        &ctx.connection_id,
        Path::new(&file_path),
        &ctx.cancel,
        &mut TaskProgressReporter(&ctx),
    )
    .await;
    let notice = match &end {
        TransferEnd::Completed {
            counts,
            first_failure,
        } => command_import_completed_notice(counts.failed, first_failure.clone()),
        _ => None,
    };
    finish_transfer_task(&ctx, end, notice, file_path).await;
}

/// 命令文件导入的主体：逐行读，每个非空行走一次 `execute_cli`（与 CLI 标签页同一条执行路径，
/// 所以 `SELECT` / `RESET` 在那里就被拒了，见 `doc/backend/sessions.md`「CLI 不能切库」）。
///
/// 单行失败记一次失败、接着执行下一行，摘要里第一条失败带行号；`MULTI` 被拦下时它到
/// `EXEC` / `DISCARD` 为止的整块都计为失败、不执行。命令文件没有「已跳过」，
/// `processed` 恒等于 `succeeded + failed`。失败原因只取错误的句子（code 与 args），不带 detail，
/// 不回显命令原文（`command_import_failure_summary`）。
///
/// 与任务外壳分开、`pub`，理由同 `export_keys_to_file`。
pub async fn import_commands_from_file(
    state: &AppState,
    connection_id: &str,
    file_path: &Path,
    cancel: &TaskCancelToken,
    progress: &mut impl ReportProgress,
) -> TransferEnd {
    let file = match tokio::fs::File::open(file_path).await {
        Ok(file) => file,
        Err(error) => return TransferEnd::Failed(AppError::NativeFailed(error.to_string())),
    };
    let mut lines = BufReader::new(file).lines();
    let mut tally = TransferTally::default();
    let mut line_number = 0_u64;
    let mut in_rejected_transaction = false;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return TransferEnd::Cancelled(tally.counts);
        }
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(error) => return TransferEnd::Failed(AppError::NativeFailed(error.to_string())),
        };
        line_number += 1;
        let CommandImportLineAction::Execute(command_line) = command_import_line_action(&line)
        else {
            continue;
        };
        if in_rejected_transaction {
            // 被拦下的 MULTI 之后、EXEC / DISCARD 为止的行都不执行：逐条跑就把事务拆成了
            // 非原子的写入，比整块失败更糟
            if closes_transaction(&command_line) {
                in_rejected_transaction = false;
            }
            tally.fail(|| command_import_skipped_in_transaction_summary(line_number));
            progress.report(tally.counts).await;
            continue;
        }
        match crate::services::connection::execute_cli(state, connection_id, &command_line).await {
            Ok(_) => tally.succeed(),
            Err(error) => {
                in_rejected_transaction = opens_transaction(&error);
                tally.fail(|| command_import_failure_summary(line_number, &error));
            }
        }
        progress.report(tally.counts).await;
    }
    TransferEnd::Completed {
        counts: tally.counts,
        first_failure: tally.first_failure,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        classify_restore_error, command_import_completed_notice, command_import_failure_summary,
        command_import_line_action, command_import_skipped_in_transaction_summary,
        import_completed_notice, import_failure_summary, CommandImportLineAction,
        RestoreErrorClass,
    };
    use crate::error::{AppError, ErrorCode};
    use crate::models::{FailureReason, ImportKeysTaskOptions, TaskNotice};
    use crate::services::task::context::TransferCounts;
    use crate::services::task::failure::own_error_reason;

    #[test]
    fn classifies_command_import_lines() {
        assert_eq!(
            command_import_line_action(""),
            CommandImportLineAction::Skip
        );
        assert_eq!(
            command_import_line_action("   "),
            CommandImportLineAction::Skip
        );
        assert_eq!(
            command_import_line_action("SET a 1"),
            CommandImportLineAction::Execute("SET a 1".into())
        );
    }

    #[test]
    fn command_import_completed_notice_reports_failed_commands_without_success_message() {
        let failure = command_import_failure_summary(
            7,
            &AppError::RedisCommandFailed("ERR unknown command".into()),
        );
        assert_eq!(
            command_import_completed_notice(0, Some(failure.clone())),
            None
        );
        let notice = command_import_completed_notice(3, Some(failure)).unwrap();
        assert_eq!(
            notice.fallback(),
            "Imported commands with 3 failed commands: line 7: Redis command failed"
        );
    }

    #[test]
    fn command_import_failure_summary_uses_line_number_and_sanitized_error_without_command_text() {
        let error = AppError::RedisCommandFailed("ERR invalid syntax for SET secret-token".into());

        let summary = command_import_failure_summary(42, &error);

        assert_eq!(summary.line, Some(42));
        let FailureReason::Error { error } = &summary.reason else {
            panic!("expected the error's sentence, got {summary:?}");
        };
        assert_eq!(error.code, "redis.command_failed");
        // 只有句子：detail 里是命令原文
        assert_eq!(error.detail, None);
        let serialized = serde_json::to_string(&summary).unwrap();
        assert!(!serialized.contains("secret-token"));
        assert!(!serialized.contains("ERR invalid syntax"));

        // 所在的事务块被拦下的行单独一种原因
        assert_eq!(
            command_import_skipped_in_transaction_summary(9).reason,
            FailureReason::SkippedInTransaction
        );
    }

    #[test]
    fn import_completed_notice_reports_skipped_and_failed_rows_with_the_first_reason() {
        let first_error: AppError = AppError::coded(ErrorCode::ImportCsvInvalidTtl).into();
        let summary = import_failure_summary(7, own_error_reason(&first_error));
        assert_eq!(summary.line, Some(7));

        let failed = TransferCounts {
            processed: 5,
            succeeded: 3,
            failed: 2,
        };
        let notice = import_completed_notice(failed, Some(summary.clone())).unwrap();
        assert_eq!(
            notice,
            TaskNotice::ImportedKeys {
                succeeded: 3,
                skipped: 0,
                failed: 2,
                first_failure: Some(summary.clone()),
            }
        );
        assert_eq!(
            notice.fallback(),
            "Imported 3 keys, 2 failed: line 7: The TTL column is not valid"
        );

        let skipped = TransferCounts {
            processed: 4,
            succeeded: 1,
            failed: 0,
        };
        assert_eq!(
            import_completed_notice(skipped, None).map(|notice| notice.fallback()),
            Some("Imported 1 keys, 3 skipped (already exist)".into())
        );

        let clean = TransferCounts {
            processed: 2,
            succeeded: 2,
            failed: 0,
        };
        assert_eq!(import_completed_notice(clean, Some(summary)), None);
    }

    #[test]
    fn restore_errors_split_into_skip_row_failure_and_fatal() {
        // 不覆盖时 BUSYKEY 是「已跳过」；开了覆盖还回 BUSYKEY 就是真失败
        assert_eq!(
            classify_restore_error(Some("BUSYKEY"), false),
            RestoreErrorClass::AlreadyExists
        );
        assert_eq!(
            classify_restore_error(Some("BUSYKEY"), true),
            RestoreErrorClass::Row
        );
        // 服务端拒了这一行：payload 版本不对、ACL
        assert_eq!(
            classify_restore_error(Some("ERR"), false),
            RestoreErrorClass::Row
        );
        assert_eq!(
            classify_restore_error(Some("NOPERM"), true),
            RestoreErrorClass::Row
        );
        // 没有错误码：断线、超时，后面每一行都会一样，任务判失败
        assert_eq!(
            classify_restore_error(None, false),
            RestoreErrorClass::Fatal
        );
    }

    #[test]
    fn deserializes_import_keys_task_options_with_camel_case_payloads() {
        let options: ImportKeysTaskOptions = serde_json::from_value(serde_json::json!({
            "filePath": "D:\\dump.csv",
            "replace": true
        }))
        .unwrap();
        assert_eq!(options.file_path, "D:\\dump.csv");
        assert!(options.replace);

        // 漏传 replace 时不覆盖：默认值必须是不会丢数据的那一边
        let defaulted: ImportKeysTaskOptions = serde_json::from_value(serde_json::json!({
            "filePath": "D:\\dump.csv"
        }))
        .unwrap();
        assert!(!defaulted.replace);
    }
}

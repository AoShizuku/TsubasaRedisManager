use crate::error::AppError;
use crate::models::FailureReason;

/// 进完成摘要的失败原因最多这么多个字符。服务端的错误原文通常一行，
/// 这里只防一条异常长的回复把整条摘要撑爆。
const TASK_FAILURE_REASON_LIMIT: usize = 200;

/// 进摘要的外部原文：只取第一行、截断。
///
/// 导出 / 导入的错误不回显参数：`DUMP` / `PTTL` / `RESTORE` 被拒时服务端只说原因
/// （`BUSYKEY …`、`ERR DUMP payload version or checksum are wrong`、`NOPERM …`），
/// 不像 CLI 导入那样可能把整行命令带回来（`command_import_failure_summary`），
/// 所以这里可以给原文 —— 跨版本导入失败，原文是用户唯一能看懂的线索。
fn failure_reason_text(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    match line.char_indices().nth(TASK_FAILURE_REASON_LIMIT) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_string(),
    }
}

/// 我们自己判出的错误（行格式错、TTL 不对、CLI 拦截、命令无效）进摘要：只带句子（code 与 args），
/// 不带 detail —— 命令文件导入时 detail 可能回显命令原文。
pub(super) fn own_error_reason(error: &AppError) -> FailureReason {
    FailureReason::Error {
        error: error.payload().sentence_only(),
    }
}

/// 回复形状不对：命令执行了，只是读不懂结果。说明是给开发者的，留在 detail。
pub(super) fn unexpected_reply(command: &str) -> FailureReason {
    FailureReason::Error {
        error: AppError::RedisCommandFailed(format!("Unexpected {command} reply")).payload(),
    }
}

/// 服务端回复的原文：`<错误码> <正文>`，与 redis-cli 里看到的一样。
/// 不用 redis-rs 的 `Display`：它把认得的错误码换成自己的拼法（`ERR` → `ResponseError:`），
/// 拿去搜文档对不上号。
fn server_reply_reason(code: &str, detail: Option<&str>) -> String {
    match detail.map(str::trim).filter(|detail| !detail.is_empty()) {
        Some(detail) => failure_reason_text(&format!("{code} {detail}")),
        None => failure_reason_text(code),
    }
}

/// pipeline 里坏掉的那一格的原因。
pub(super) fn server_error_reason(error: &redis::ServerError) -> FailureReason {
    FailureReason::Raw {
        text: server_reply_reason(error.code(), error.details()),
    }
}

/// 一条命令失败的原因：有服务端错误码时给回复原文，否则（断线、超时）给连接层的原文。
pub(super) fn redis_error_reason(error: &redis::RedisError) -> FailureReason {
    let text = match error.code() {
        Some(code) => server_reply_reason(code, error.detail()),
        None => failure_reason_text(&error.to_string()),
    };
    FailureReason::Raw { text }
}

#[cfg(test)]
mod tests {
    use super::{own_error_reason, redis_error_reason};
    use crate::error::{AppError, ErrorCode};
    use crate::models::FailureReason;

    #[test]
    fn failure_reason_keeps_the_first_line_and_truncates_long_replies() {
        let error = redis::RedisError::from(std::io::Error::other(
            "ERR DUMP payload version or checksum are wrong\nsecond line",
        ));
        let FailureReason::Raw { text } = redis_error_reason(&error) else {
            panic!("a connection-level error is raw text");
        };
        assert!(
            text.ends_with("ERR DUMP payload version or checksum are wrong"),
            "{text}"
        );

        let long = redis::RedisError::from(std::io::Error::other("错".repeat(500)));
        let FailureReason::Raw { text } = redis_error_reason(&long) else {
            panic!("a connection-level error is raw text");
        };
        assert_eq!(text.chars().count(), 201);
        assert!(text.ends_with('…'));

        // 我们自己的错误只带句子
        let own = own_error_reason(&AppError::coded(ErrorCode::ImportCsvInvalidTtl).into());
        assert!(
            matches!(own, FailureReason::Error { error } if error.code == "import.csv_invalid_ttl")
        );
    }
}

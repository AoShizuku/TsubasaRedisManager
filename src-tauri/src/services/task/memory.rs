use super::context::{
    require_connection_name, require_session_runtime, spawn_task, TaskCounts, TaskCtx,
    TaskEventSink,
};
use super::registry::cancel_task;
use super::scan::{normalize_scan_count, normalize_scan_pattern};
use super::scan_page::scan_page_for_connection;
use crate::error::{AppError, AppResult};
use crate::models::TaskEventItem;
use crate::services::executor::RedisExecutor;
use crate::services::redis_values;
use crate::state::AppState;

pub async fn start_memory_analysis_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    options: crate::models::MemoryAnalysisTaskOptions,
) -> AppResult<crate::models::TaskStarted> {
    let connection_name = require_connection_name(state, &connection_id).await?;
    let run = MemoryAnalysisRun {
        pattern: normalize_scan_pattern(options.pattern),
        count: normalize_scan_count(options.count),
        min_size: options.min_size,
        max_results: options.max_results.unwrap_or(200_000),
    };
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        "memory_analysis".into(),
        vec![],
        move |ctx| run_memory_analysis_task(ctx, run),
    )
    .await
}

struct MemoryAnalysisRun {
    pattern: Option<String>,
    count: usize,
    min_size: Option<u64>,
    max_results: usize,
}

fn should_honor_cancel_after_memory_key(
    has_more_current_keys: bool,
    has_more_scan_pages: bool,
) -> bool {
    has_more_current_keys || has_more_scan_pages
}

async fn run_memory_analysis_task(ctx: TaskCtx, run: MemoryAnalysisRun) {
    let MemoryAnalysisRun {
        pattern,
        count,
        min_size,
        max_results,
    } = run;
    let mut cursor = "0".to_string();
    let mut counts = TaskCounts::default();
    let mut emitted = 0_usize;

    if ctx.stop_if_cancelled().await {
        return;
    }

    if max_results == 0 {
        ctx.finish(None, vec![]).await;
        return;
    }

    loop {
        if ctx.stop_if_cancelled().await {
            return;
        }

        let page = scan_page_for_connection(
            &ctx.state,
            &ctx.connection_id,
            &cursor,
            pattern.as_deref(),
            count,
        )
        .await;

        if ctx.stop_if_cancelled().await {
            return;
        }

        let (next_cursor, keys) = match page {
            Ok(page) => page,
            Err(error) => {
                ctx.fail(&error).await;
                return;
            }
        };

        let mut items = Vec::new();
        let key_count = keys.len();
        let has_more_scan_pages = next_cursor != "0";
        for (key_index, key) in keys.into_iter().enumerate() {
            if emitted >= max_results {
                break;
            }

            if ctx.stop_if_cancelled().await {
                return;
            }

            let size = memory_usage_for_connection(&ctx.state, &ctx.connection_id, &key).await;

            match size {
                Ok(size) => {
                    counts.succeed();
                    if let Some(item) =
                        memory_result_item_for_success(&key, size, min_size, emitted, max_results)
                    {
                        emitted += 1;
                        items.push(item);
                    }
                }
                Err(error) => {
                    // 连接没了，后面每个 key 都会一样失败：任务判失败。
                    // 其余错误（ACL、这个 key 量不了）只记这一个 key。
                    if is_connection_not_found(&error) {
                        ctx.fail(&error).await;
                        return;
                    }
                    counts.fail();
                    if let Some(item) =
                        memory_result_item_for_error(&key, min_size, emitted, max_results)
                    {
                        emitted += 1;
                        items.push(item);
                    }
                }
            }

            if ctx.cancel_requested() {
                let has_more_current_keys = key_index + 1 < key_count && emitted < max_results;
                let has_more_scan_pages = has_more_scan_pages && emitted < max_results;
                if should_honor_cancel_after_memory_key(has_more_current_keys, has_more_scan_pages)
                {
                    let _ = cancel_task(&ctx.state, &ctx.task_id).await;
                    ctx.report(counts, items).await;
                    return;
                }
            }
        }

        ctx.report(counts, items).await;

        cursor = next_cursor;
        if cursor == "0" || emitted >= max_results {
            ctx.finish(None, vec![]).await;
            return;
        }
    }
}

pub fn should_include_memory_result(size: u64, min_size: Option<u64>) -> bool {
    min_size.map(|min| size >= min).unwrap_or(true)
}

/// 内存分析一个 key 量成功后的事件项；被 `min_size` 筛掉或已到 `max_results` 时不出。
///
/// key 交成 `RedisText`：非 UTF-8 的走 `base64`。`pub` 是给 e2e 用的，
/// 与 `memory_usage_for_connection` 一起拼出任务循环里每个 key 的那一步。
pub fn memory_result_item_for_success(
    key: &[u8],
    size: u64,
    min_size: Option<u64>,
    emitted: usize,
    max_results: usize,
) -> Option<TaskEventItem> {
    if emitted >= max_results || !should_include_memory_result(size, min_size) {
        return None;
    }
    Some(TaskEventItem::Memory {
        key: redis_values::text_from_bytes(key),
        size,
    })
}

fn memory_result_item_for_error(
    key: &[u8],
    min_size: Option<u64>,
    emitted: usize,
    max_results: usize,
) -> Option<TaskEventItem> {
    if emitted >= max_results || min_size.unwrap_or(0) > 0 {
        return None;
    }
    Some(TaskEventItem::Memory {
        key: redis_values::text_from_bytes(key),
        size: 0,
    })
}

/// 量一个 key 的 `MEMORY USAGE`，连接从会话里取。内存分析逐个 key 走这里。
///
/// key 是扫回来的原始字节，原样发出去：有损转换出来的名字不会报错，只会因为 key 不存在
/// 回 nil、记成 0 字节。与 `delete_chunk_for_connection` 一样是 `pub` 的，理由见那里
/// （`tests/redis_binary_keys.rs`）。
pub async fn memory_usage_for_connection(
    state: &AppState,
    connection_id: &str,
    key: &[u8],
) -> AppResult<u64> {
    let runtime = require_session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    memory_usage_for_key(&mut executor, key).await
}

async fn memory_usage_for_key(executor: &mut RedisExecutor, key: &[u8]) -> AppResult<u64> {
    let mut command = redis::cmd("MEMORY");
    command.arg("USAGE").arg(key);
    let value = executor.query_raw(command).await?;
    if matches!(value, redis::Value::Nil) {
        return Ok(0);
    }
    let size: i64 = redis::FromRedisValue::from_redis_value(value)
        .map_err(|e| AppError::RedisCommandFailed(e.to_string()))?;
    Ok(size.max(0) as u64)
}

fn is_connection_not_found(error: &AppError) -> bool {
    matches!(error, AppError::ConnectionNotFound(_))
}

#[cfg(test)]
mod tests {
    use super::{
        memory_result_item_for_error, memory_result_item_for_success,
        should_honor_cancel_after_memory_key, should_include_memory_result,
    };
    use crate::models::TaskEventItem;
    use crate::services::redis_values::text_from_bytes;

    #[test]
    fn filters_memory_results_by_min_size() {
        assert!(should_include_memory_result(4096, Some(1024)));
        assert!(should_include_memory_result(1024, Some(1024)));
        assert!(!should_include_memory_result(512, Some(1024)));
        assert!(should_include_memory_result(0, None));
        assert!(should_include_memory_result(0, Some(0)));
    }

    #[test]
    fn builds_memory_success_items_only_when_filter_and_limit_allow() {
        assert_eq!(
            memory_result_item_for_success(b"user:1", 2048, Some(1024), 0, 10),
            Some(TaskEventItem::Memory {
                key: text_from_bytes(b"user:1"),
                size: 2048
            })
        );
        assert_eq!(
            memory_result_item_for_success(b"user:1", 512, Some(1024), 0, 10),
            None
        );
        assert_eq!(
            memory_result_item_for_success(b"user:1", 2048, None, 10, 10),
            None
        );
    }

    #[test]
    fn memory_items_carry_non_utf8_keys_as_base64() {
        // 扫回来的是原始字节；非 UTF-8 的 key 不能被有损转换成 `\u{FFFD}` 交给前端
        let item = memory_result_item_for_success(b"user:\xff\xfe:1", 2048, None, 0, 10)
            .expect("no filter, under the limit");

        assert_eq!(
            serde_json::to_value(item).unwrap(),
            serde_json::json!({
                "type": "memory",
                "key": { "text": null, "base64": "dXNlcjr//jox", "totalBytes": null },
                "size": 2048
            })
        );
    }

    #[test]
    fn builds_zero_size_memory_items_for_errors_without_positive_min_size() {
        assert_eq!(
            memory_result_item_for_error(b"user:1", None, 0, 10),
            Some(TaskEventItem::Memory {
                key: text_from_bytes(b"user:1"),
                size: 0
            })
        );
        assert_eq!(
            memory_result_item_for_error(b"user:1", Some(0), 0, 10),
            Some(TaskEventItem::Memory {
                key: text_from_bytes(b"user:1"),
                size: 0
            })
        );
        assert_eq!(
            memory_result_item_for_error(b"user:1", Some(1), 0, 10),
            None
        );
        assert_eq!(memory_result_item_for_error(b"user:1", None, 10, 10), None);
    }

    #[test]
    fn honors_cancel_after_memory_key_only_when_more_work_remains() {
        assert!(!should_honor_cancel_after_memory_key(false, false));
        assert!(should_honor_cancel_after_memory_key(true, false));
        assert!(should_honor_cancel_after_memory_key(false, true));
    }
}

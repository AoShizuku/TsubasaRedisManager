use super::context::{TaskCancelToken, TaskCounts, TaskPauseFlag};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{
    KeyEntry, TaskEventItem, TaskNotice, TaskProgressEvent, TaskStatus, TaskStatusSnapshot,
};
use crate::state::{AppState, TaskRecord};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub async fn register_task(
    state: &AppState,
    connection_id: String,
    connection_name: String,
    task_type: String,
) -> TaskStatusSnapshot {
    let task_id = uuid::Uuid::new_v4().to_string();
    let record = TaskRecord {
        committing: false,
        task_id: task_id.clone(),
        connection_id,
        connection_name,
        task_type,
        status: TaskStatus::Started,
        processed: 0,
        succeeded: 0,
        failed: 0,
        total: None,
        estimated_progress: None,
        notice: None,
        cancel: Arc::new(AtomicBool::new(false)),
        paused: Arc::new(AtomicBool::new(false)),
    };
    let snapshot = snapshot(&record);
    state.tasks.lock().await.insert(task_id, record);
    snapshot
}

pub async fn cancel_task(state: &AppState, task_id: &str) -> AppResult<TaskStatusSnapshot> {
    let mut tasks = state.tasks.lock().await;
    let record = tasks
        .get_mut(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    if record.task_type == "clone_key"
        && matches!(record.status, TaskStatus::Started | TaskStatus::Progress)
    {
        if record.committing {
            return Err(AppError::coded(ErrorCode::CloneCommitting).into());
        }
        record.cancel.store(true, Ordering::SeqCst);
        record.notice = Some(TaskNotice::CloneCancelling);
        return Ok(snapshot(record));
    }
    if transition_task_status(record, TaskStatus::Cancelled) {
        record.cancel.store(true, Ordering::SeqCst);
    }
    Ok(snapshot(record))
}

pub async fn get_task_status(state: &AppState, task_id: &str) -> AppResult<TaskStatusSnapshot> {
    let tasks = state.tasks.lock().await;
    let record = tasks
        .get(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    Ok(snapshot(record))
}

pub async fn mark_task_progress(
    state: &AppState,
    task_id: &str,
    processed: u64,
    succeeded: u64,
    failed: u64,
    total: Option<u64>,
) -> AppResult<TaskStatusSnapshot> {
    let mut tasks = state.tasks.lock().await;
    let record = tasks
        .get_mut(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    if transition_task_status(record, TaskStatus::Progress) {
        record.processed = processed;
        record.succeeded = succeeded;
        record.failed = failed;
        record.total = total;
    }
    Ok(snapshot(record))
}

#[derive(Clone, Copy)]
pub(super) struct KeyProgressUpdate {
    /// MATCH 下拿不到「已检查了多少个」，所以没有分母：`total` 恒为空。
    pub(super) counts: TaskCounts,
    /// 扫描任务的近似进度（0..=1）。`ScanProgressEstimator` 自身持有高水位，
    /// 一旦观测成功过就不会再给 `None`，所以这里可以直接落进 record。
    pub(super) estimated_progress: Option<f64>,
}

pub async fn mark_task_completed(state: &AppState, task_id: &str) -> AppResult<TaskStatusSnapshot> {
    let mut tasks = state.tasks.lock().await;
    let record = tasks
        .get_mut(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    transition_task_status(record, TaskStatus::Completed);
    Ok(snapshot(record))
}

/// 活干完了：除非已经失败，一律置完成、带上完成摘要（可以为空）。
///
/// 取消晚于最后一批到达时以完成为准——活已经干完了，状态要对得上库里与磁盘上
/// （导出的文件已经改名落地）。批量删除、批量 TTL、导入导出、位图计数、内存分析用。
/// 与 `mark_task_completed` 不同：那边终态（包括取消）不被覆盖，扫描、Monitor、订阅用。
pub(super) async fn mark_task_completed_with_notice(
    state: &AppState,
    task_id: &str,
    notice: Option<TaskNotice>,
) -> AppResult<TaskStatusSnapshot> {
    let mut tasks = state.tasks.lock().await;
    let record = tasks
        .get_mut(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    if record.status != TaskStatus::Failed {
        record.status = TaskStatus::Completed;
        record.notice = notice;
    }
    Ok(snapshot(record))
}

/// 失败原因只带句子（`code` 与 `args`），不带 detail：命令文件导入时 detail 可能回显命令原文。
pub async fn mark_task_failed(
    state: &AppState,
    task_id: &str,
    error: &AppError,
) -> AppResult<TaskStatusSnapshot> {
    let mut tasks = state.tasks.lock().await;
    let record = tasks
        .get_mut(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    if transition_task_status(record, TaskStatus::Failed) {
        record.notice = Some(TaskNotice::Failed {
            error: error.payload().sentence_only(),
        });
    }
    Ok(snapshot(record))
}

pub async fn task_cancel_token(state: &AppState, task_id: &str) -> AppResult<TaskCancelToken> {
    let tasks = state.tasks.lock().await;
    let record = tasks
        .get(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    Ok(record.cancel.clone())
}

pub async fn task_pause_flag(state: &AppState, task_id: &str) -> AppResult<TaskPauseFlag> {
    let tasks = state.tasks.lock().await;
    let record = tasks
        .get(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    Ok(record.paused.clone())
}

/// 设置任务的暂停标志（`redis_set_task_paused` 的实现）。
///
/// **暂停刻意不是一个 `TaskStatus`**：它服务「窗口隐藏时停手、显示时继续」
/// 这一场景 —— 用户根本不在看界面，不需要一个 UI 可见的状态；往枚举里加
/// 一格会级联到前端所有任务消费点（状态标签、终态判断、事件过滤）。
/// 运行时标志 + 循环页间等待就够了，恢复后从当前游标继续。
/// 终态任务上设置暂停无意义但也无害 —— 循环早已退出，不另做校验。
pub async fn set_task_paused(
    state: &AppState,
    task_id: &str,
    paused: bool,
) -> AppResult<TaskStatusSnapshot> {
    let tasks = state.tasks.lock().await;
    let record = tasks
        .get(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    record.paused.store(paused, Ordering::SeqCst);
    Ok(snapshot(record))
}

/// 事件的那句话（`message` / `notice`）随快照：完成摘要、失败原因都先落进记录，再由事件带出去。
pub fn progress_event(
    snapshot: &TaskStatusSnapshot,
    items: Vec<TaskEventItem>,
) -> TaskProgressEvent {
    TaskProgressEvent {
        task_id: snapshot.task_id.clone(),
        connection_id: snapshot.connection_id.clone(),
        connection_name: snapshot.connection_name.clone(),
        task_type: snapshot.task_type.clone(),
        status: snapshot.status.clone(),
        processed: snapshot.processed,
        succeeded: snapshot.succeeded,
        failed: snapshot.failed,
        total: snapshot.total,
        estimated_progress: snapshot.estimated_progress,
        items,
        message: snapshot.message.clone(),
        notice: snapshot.notice.clone(),
    }
}

fn progress_event_for_keys(
    snapshot: &TaskStatusSnapshot,
    keys: Vec<KeyEntry>,
) -> Option<TaskProgressEvent> {
    if snapshot.status != TaskStatus::Progress {
        return None;
    }
    let items = keys
        .into_iter()
        .map(|entry| TaskEventItem::Key {
            key: entry.key,
            key_type: entry.key_type,
            ttl: entry.ttl,
        })
        .collect();
    Some(progress_event(snapshot, items))
}

pub(super) fn progress_event_for_key_record(
    record: &mut TaskRecord,
    update: KeyProgressUpdate,
    keys: Vec<KeyEntry>,
) -> Option<TaskProgressEvent> {
    if !transition_task_status(record, TaskStatus::Progress) {
        return None;
    }
    record.processed = update.counts.processed;
    record.succeeded = update.counts.succeeded;
    record.failed = update.counts.failed;
    record.total = None;
    record.estimated_progress = update.estimated_progress;
    let snapshot = snapshot(record);
    progress_event_for_keys(&snapshot, keys)
}

pub fn snapshot(record: &TaskRecord) -> TaskStatusSnapshot {
    TaskStatusSnapshot {
        task_id: record.task_id.clone(),
        connection_id: record.connection_id.clone(),
        connection_name: record.connection_name.clone(),
        task_type: record.task_type.clone(),
        status: record.status.clone(),
        processed: record.processed,
        succeeded: record.succeeded,
        failed: record.failed,
        total: record.total,
        estimated_progress: record.estimated_progress,
        message: record.notice.as_ref().map(TaskNotice::fallback),
        notice: record.notice.clone(),
    }
}

fn transition_task_status(record: &mut TaskRecord, status: TaskStatus) -> bool {
    if is_terminal_status(&record.status) {
        return false;
    }
    record.status = status;
    true
}

fn is_terminal_status(status: &TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Completed | TaskStatus::Cancelled | TaskStatus::Failed
    )
}

/// 记一次计数进度。批量删除、批量 TTL、内存分析、导出导入共用。
///
/// 终态（完成 / 失败）不被进度覆盖，取消态保持取消 ——
/// 否则一个还在飞的 chunk 回来会把任务"复活"成进行中。
pub(super) async fn mark_task_counts(
    state: &AppState,
    task_id: &str,
    counts: TaskCounts,
) -> AppResult<TaskStatusSnapshot> {
    let mut tasks = state.tasks.lock().await;
    let record = tasks
        .get_mut(task_id)
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))?;
    if matches!(record.status, TaskStatus::Completed | TaskStatus::Failed) {
        return Ok(snapshot(record));
    }
    if record.status != TaskStatus::Cancelled {
        record.status = TaskStatus::Progress;
    }
    record.processed = counts.processed;
    record.succeeded = counts.succeeded;
    record.failed = counts.failed;
    record.total = None;
    Ok(snapshot(record))
}

#[cfg(test)]
mod tests {
    use super::{
        cancel_task, get_task_status, mark_task_completed, mark_task_completed_with_notice,
        mark_task_counts, mark_task_failed, mark_task_progress, progress_event,
        progress_event_for_key_record, progress_event_for_keys, register_task, set_task_paused,
        task_cancel_token, task_pause_flag, KeyProgressUpdate,
    };
    use crate::error::AppError;
    use crate::models::{KeyEntry, TaskEventItem, TaskNotice, TaskStatus, TaskStatusSnapshot};
    use crate::services::redis_values::text_from_bytes;
    use crate::services::task::context::TaskCounts;
    use crate::services::task::test_support::failed_code;
    use crate::state::AppState;
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn set_task_paused_toggles_flag_without_changing_status() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "search_keys".into(),
        )
        .await;
        let flag = task_pause_flag(&state, &started.task_id).await.unwrap();
        assert!(!flag.load(Ordering::SeqCst));

        let snapshot = set_task_paused(&state, &started.task_id, true)
            .await
            .unwrap();
        // 暂停是运行时标志，不是任务状态 —— 快照的 status 不许被它改动
        assert_eq!(snapshot.status, TaskStatus::Started);
        assert!(flag.load(Ordering::SeqCst));

        let snapshot = set_task_paused(&state, &started.task_id, false)
            .await
            .unwrap();
        assert_eq!(snapshot.status, TaskStatus::Started);
        assert!(!flag.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn set_task_paused_on_missing_task_returns_normalized_error() {
        let state = AppState::default();

        let err = set_task_paused(&state, "missing", true).await.unwrap_err();

        assert_eq!(err.payload().code, "redis.task_not_found");
    }

    #[tokio::test]
    async fn registers_queries_and_cancels_tasks() {
        let state = AppState::default();

        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "load_all_keys".into(),
        )
        .await;

        assert_eq!(started.connection_id, "conn-1");
        assert_eq!(started.connection_name, "local");
        assert_eq!(started.task_type, "load_all_keys");
        assert_eq!(started.status, TaskStatus::Started);

        let queried = get_task_status(&state, &started.task_id).await.unwrap();
        assert_eq!(queried.task_id, started.task_id);
        assert_eq!(queried.status, TaskStatus::Started);

        let cancel_token = task_cancel_token(&state, &started.task_id).await.unwrap();
        let cancelled = cancel_task(&state, &started.task_id).await.unwrap();
        assert_eq!(cancelled.status, TaskStatus::Cancelled);
        assert!(cancel_token.load(Ordering::SeqCst));

        let queried_after_cancel = get_task_status(&state, &started.task_id).await.unwrap();
        assert_eq!(queried_after_cancel.status, TaskStatus::Cancelled);
    }

    #[tokio::test]
    async fn cancelling_missing_task_returns_normalized_error() {
        let state = AppState::default();

        let err = cancel_task(&state, "missing").await.unwrap_err();

        assert_eq!(err.payload().code, "redis.task_not_found");
    }

    #[tokio::test]
    async fn updates_progress_and_builds_event_payload() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "memory_analysis".into(),
        )
        .await;

        let snapshot = mark_task_progress(&state, &started.task_id, 10, 8, 2, None)
            .await
            .unwrap();
        let event = progress_event(
            &snapshot,
            vec![TaskEventItem::Memory {
                key: text_from_bytes(b"user:1"),
                size: 42,
            }],
        );

        assert_eq!(snapshot.processed, 10);
        assert_eq!(snapshot.succeeded, 8);
        assert_eq!(snapshot.failed, 2);
        assert_eq!(event.task_id, snapshot.task_id);
        assert_eq!(event.connection_id, "conn-1");
        assert_eq!(event.connection_name, "local");
        assert_eq!(event.task_type, "memory_analysis");
        assert_eq!(event.status, TaskStatus::Progress);
        assert_eq!(event.processed, 10);
        assert_eq!(event.succeeded, 8);
        assert_eq!(event.failed, 2);
        assert_eq!(event.total, None);
        // 进度事件的那句话随快照：还没结束的任务没有
        assert_eq!(event.message, None);
        assert_eq!(event.notice, None);
        assert_eq!(
            event.items,
            vec![TaskEventItem::Memory {
                key: text_from_bytes(b"user:1"),
                size: 42
            }]
        );
    }

    #[tokio::test]
    async fn marks_task_failed_with_message() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "batch_delete".into(),
        )
        .await;

        let snapshot = mark_task_failed(
            &state,
            &started.task_id,
            &AppError::TaskFailed("delete failed".into()),
        )
        .await
        .unwrap();

        assert_eq!(snapshot.status, TaskStatus::Failed);
        assert_eq!(failed_code(&snapshot), Some("redis.task_failed"));
    }

    #[test]
    fn terminal_snapshots_do_not_build_key_progress_events() {
        let snapshot = TaskStatusSnapshot {
            task_id: "task-1".into(),
            connection_id: "conn-1".into(),
            connection_name: "local".into(),
            task_type: "load_all_keys".into(),
            status: TaskStatus::Cancelled,
            processed: 2,
            succeeded: 2,
            failed: 0,
            total: None,
            estimated_progress: None,
            message: None,
            notice: None,
        };

        let event = progress_event_for_keys(
            &snapshot,
            vec![KeyEntry {
                key: text_from_bytes(b"key:1"),
                key_type: Some("string".into()),
                ttl: None,
            }],
        );

        assert_eq!(event, None);
    }

    #[test]
    fn key_progress_events_carry_type_and_ttl_per_entry() {
        let snapshot = TaskStatusSnapshot {
            task_id: "task-1".into(),
            connection_id: "conn-1".into(),
            connection_name: "local".into(),
            task_type: "search_keys".into(),
            status: TaskStatus::Progress,
            processed: 2,
            succeeded: 2,
            failed: 0,
            total: None,
            estimated_progress: None,
            message: None,
            notice: None,
        };

        let event = progress_event_for_keys(
            &snapshot,
            vec![
                KeyEntry {
                    key: text_from_bytes(b"user:1"),
                    key_type: Some("hash".into()),
                    ttl: Some(120),
                },
                // SCAN 与 TYPE 之间被删掉的 key：类型缺失但仍要上报
                KeyEntry {
                    key: text_from_bytes(b"user:2"),
                    key_type: None,
                    ttl: None,
                },
            ],
        )
        .unwrap();

        assert_eq!(
            event.items,
            vec![
                TaskEventItem::Key {
                    key: text_from_bytes(b"user:1"),
                    key_type: Some("hash".into()),
                    ttl: Some(120),
                },
                TaskEventItem::Key {
                    key: text_from_bytes(b"user:2"),
                    key_type: None,
                    ttl: None,
                },
            ]
        );
    }

    #[tokio::test]
    async fn cancelled_task_record_does_not_build_key_progress_event() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "load_all_keys".into(),
        )
        .await;
        cancel_task(&state, &started.task_id).await.unwrap();

        let mut tasks = state.tasks.lock().await;
        let record = tasks.get_mut(&started.task_id).unwrap();
        let event = progress_event_for_key_record(
            record,
            KeyProgressUpdate {
                counts: TaskCounts {
                    processed: 1,
                    succeeded: 1,
                    failed: 0,
                },
                estimated_progress: None,
            },
            vec![KeyEntry {
                key: text_from_bytes(b"key:1"),
                key_type: Some("string".into()),
                ttl: None,
            }],
        );

        assert_eq!(event, None);
        assert_eq!(record.status, TaskStatus::Cancelled);
        assert_eq!(record.processed, 0);
    }

    #[tokio::test]
    async fn terminal_states_ignore_later_transitions() {
        let state = AppState::default();
        let cancelled = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "memory_analysis".into(),
        )
        .await;
        cancel_task(&state, &cancelled.task_id).await.unwrap();

        let after_progress = mark_task_progress(&state, &cancelled.task_id, 10, 8, 2, Some(20))
            .await
            .unwrap();
        assert_eq!(after_progress.status, TaskStatus::Cancelled);
        assert_eq!(after_progress.processed, 0);
        assert_eq!(after_progress.total, None);

        let after_completed = mark_task_completed(&state, &cancelled.task_id)
            .await
            .unwrap();
        assert_eq!(after_completed.status, TaskStatus::Cancelled);

        let completed = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "batch_delete".into(),
        )
        .await;
        mark_task_completed(&state, &completed.task_id)
            .await
            .unwrap();
        let after_cancel = cancel_task(&state, &completed.task_id).await.unwrap();
        assert_eq!(after_cancel.status, TaskStatus::Completed);

        let failed = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "batch_delete".into(),
        )
        .await;
        mark_task_failed(
            &state,
            &failed.task_id,
            &AppError::TaskFailed("delete failed".into()),
        )
        .await
        .unwrap();
        let after_failed_progress = mark_task_progress(&state, &failed.task_id, 10, 8, 2, Some(20))
            .await
            .unwrap();
        assert_eq!(after_failed_progress.status, TaskStatus::Failed);
        assert_eq!(
            failed_code(&after_failed_progress),
            Some("redis.task_failed")
        );
        assert_eq!(after_failed_progress.processed, 0);
    }

    #[tokio::test]
    async fn batch_delete_success_progress_updates_counts_after_cancel_arrives() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "batch_delete".into(),
        )
        .await;
        cancel_task(&state, &started.task_id).await.unwrap();

        let snapshot = mark_task_counts(
            &state,
            &started.task_id,
            TaskCounts {
                processed: 3,
                succeeded: 2,
                failed: 0,
            },
        )
        .await
        .unwrap();

        assert_eq!(snapshot.status, TaskStatus::Cancelled);
        assert_eq!(snapshot.processed, 3);
        assert_eq!(snapshot.succeeded, 2);
        assert_eq!(snapshot.failed, 0);
    }

    /// 「活干完了」的完成：取消晚于最后一批到达时以完成为准。
    #[tokio::test]
    async fn finished_work_completes_from_cancelled() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "batch_delete".into(),
        )
        .await;
        cancel_task(&state, &started.task_id).await.unwrap();

        let snapshot = mark_task_completed_with_notice(&state, &started.task_id, None)
            .await
            .unwrap();

        assert_eq!(snapshot.status, TaskStatus::Completed);
    }

    #[tokio::test]
    async fn batch_delete_dry_run_completion_carries_the_match_count() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "batch_delete_dry_run".into(),
        )
        .await;

        let snapshot = mark_task_completed_with_notice(
            &state,
            &started.task_id,
            Some(TaskNotice::Matched { keys: 12_431 }),
        )
        .await
        .unwrap();

        assert_eq!(snapshot.status, TaskStatus::Completed);
        assert_eq!(snapshot.message.as_deref(), Some("Matched 12431 keys"));
    }

    #[tokio::test]
    async fn finished_work_does_not_overwrite_failed() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "batch_delete".into(),
        )
        .await;
        mark_task_failed(
            &state,
            &started.task_id,
            &AppError::TaskFailed("delete failed".into()),
        )
        .await
        .unwrap();

        let snapshot = mark_task_completed_with_notice(&state, &started.task_id, None)
            .await
            .unwrap();

        assert_eq!(snapshot.status, TaskStatus::Failed);
        assert_eq!(failed_code(&snapshot), Some("redis.task_failed"));
    }

    #[tokio::test]
    async fn memory_analysis_progress_updates_cancelled_after_key_completed_in_flight() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "memory_analysis".into(),
        )
        .await;
        cancel_task(&state, &started.task_id).await.unwrap();

        let snapshot = mark_task_counts(
            &state,
            &started.task_id,
            TaskCounts {
                processed: 1,
                succeeded: 1,
                failed: 0,
            },
        )
        .await
        .unwrap();
        let event = progress_event(
            &snapshot,
            vec![TaskEventItem::Memory {
                key: text_from_bytes(b"user:1"),
                size: 2048,
            }],
        );

        assert_eq!(snapshot.status, TaskStatus::Cancelled);
        assert_eq!(snapshot.processed, 1);
        assert_eq!(snapshot.succeeded, 1);
        assert_eq!(snapshot.failed, 0);
        assert_eq!(
            event.items,
            vec![TaskEventItem::Memory {
                key: text_from_bytes(b"user:1"),
                size: 2048
            }]
        );
    }

    #[tokio::test]
    async fn memory_analysis_progress_does_not_overwrite_failed() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "memory_analysis".into(),
        )
        .await;
        mark_task_failed(
            &state,
            &started.task_id,
            &AppError::TaskFailed("memory failed".into()),
        )
        .await
        .unwrap();

        let snapshot = mark_task_counts(
            &state,
            &started.task_id,
            TaskCounts {
                processed: 1,
                succeeded: 1,
                failed: 0,
            },
        )
        .await
        .unwrap();

        assert_eq!(snapshot.status, TaskStatus::Failed);
        assert_eq!(failed_code(&snapshot), Some("redis.task_failed"));
        assert_eq!(snapshot.processed, 0);
        assert_eq!(snapshot.succeeded, 0);
        assert_eq!(snapshot.failed, 0);
    }

    #[tokio::test]
    async fn scan_progress_lands_in_key_progress_events_and_snapshots() {
        let state = AppState::default();
        let started = register_task(
            &state,
            "conn-1".into(),
            "local".into(),
            "search_keys".into(),
        )
        .await;

        let mut tasks = state.tasks.lock().await;
        let record = tasks.get_mut(&started.task_id).unwrap();
        let event = progress_event_for_key_record(
            record,
            KeyProgressUpdate {
                counts: TaskCounts {
                    processed: 1,
                    succeeded: 1,
                    failed: 0,
                },
                estimated_progress: Some(0.25),
            },
            vec![],
        )
        .unwrap();

        assert_eq!(event.estimated_progress, Some(0.25));
        assert_eq!(super::snapshot(record).estimated_progress, Some(0.25));
    }
}

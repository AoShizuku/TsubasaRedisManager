mod batch;
mod bitcount;
mod context;
mod csv;
mod export;
mod failure;
mod import;
mod memory;
mod monitor;
mod registry;
mod scan;
mod scan_estimate;
mod scan_page;
mod transfer;

pub(crate) use batch::current_unix_seconds;
pub use batch::{
    apply_ttl_batch, apply_ttl_for_connection, delete_chunk_for_connection, delete_key_chunk,
    start_batch_delete_task, start_batch_ttl_task, TtlSpec,
};
pub use bitcount::{count_bits_in_chunks, start_bitcount_task, BitCountEnd};
pub use context::{
    require_connection_name, BatchTtlProgress, TaskCancelToken, TaskCounts, TaskEventSink,
    TaskPauseFlag, TransferCounts,
};
pub use export::{
    dump_key_chunk, dump_keys_for_connection, export_keys_to_file, part_path,
    start_export_keys_task, ExportScope, KeyDump, PartFile,
};
pub use import::{
    import_commands_from_file, import_keys_from_file, start_import_commands_task,
    start_import_keys_task,
};
pub use memory::{
    memory_result_item_for_success, memory_usage_for_connection, should_include_memory_result,
    start_memory_analysis_task,
};
pub use monitor::{start_monitor_task, start_subscription_task};
pub use registry::{
    cancel_task, get_task_status, mark_task_completed, mark_task_failed, mark_task_progress,
    progress_event, register_task, set_task_paused, snapshot, task_cancel_token, task_pause_flag,
};
pub use scan::{
    normalize_scan_count, normalize_scan_pattern, start_load_all_keys_task, start_search_keys_task,
};
pub use scan_estimate::ScanProgressEstimator;
pub use scan_page::{
    build_scan_command, scan_and_annotate_one_page, scan_one_page, scan_one_page_with_nodes,
    KeyBatch, ScanPage,
};
pub use transfer::{ReportProgress, TransferEnd};

#[cfg(test)]
mod test_support {
    use super::context::{TaskCtx, TaskEventSink};
    use super::registry::register_task;
    use crate::models::{FailureReason, TaskNotice, TaskProgressEvent, TaskStatusSnapshot};
    use crate::state::AppState;
    use std::sync::Arc;

    /// 失败快照里那个错误的 code。
    pub(super) fn failed_code(snapshot: &TaskStatusSnapshot) -> Option<&str> {
        match &snapshot.notice {
            Some(TaskNotice::Failed { error }) => Some(error.code.as_str()),
            _ => None,
        }
    }

    pub(super) fn raw(text: &str) -> FailureReason {
        FailureReason::Raw { text: text.into() }
    }

    pub(super) type RecordedEvents = Arc<std::sync::Mutex<Vec<TaskProgressEvent>>>;

    /// 登记一个任务，接上一个把事件记下来的 sink。
    pub(super) async fn attached_ctx(
        state: &AppState,
        task_type: &str,
    ) -> (TaskCtx, RecordedEvents) {
        let started = register_task(state, "conn-1".into(), "local".into(), task_type.into()).await;
        let events: RecordedEvents = Arc::default();
        let recorder = events.clone();
        let sink: TaskEventSink = Arc::new(move |event| recorder.lock().unwrap().push(event));
        let ctx = TaskCtx::attach(sink, state, started.task_id, "conn-1".into())
            .await
            .unwrap();
        (ctx, events)
    }

    pub(super) fn take_events(events: &RecordedEvents) -> Vec<TaskProgressEvent> {
        std::mem::take(&mut *events.lock().unwrap())
    }

    pub(super) fn only_event(events: &RecordedEvents) -> TaskProgressEvent {
        let mut taken = take_events(events);
        assert_eq!(taken.len(), 1, "expected exactly one event: {taken:?}");
        taken.remove(0)
    }
}

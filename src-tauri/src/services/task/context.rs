use super::registry::{
    cancel_task, mark_task_completed, mark_task_completed_with_notice, mark_task_counts,
    mark_task_failed, mark_task_progress, progress_event, progress_event_for_key_record,
    register_task, task_cancel_token, task_pause_flag, KeyProgressUpdate,
};
use crate::error::{AppError, AppResult};
use crate::models::{
    KeyEntry, TaskEventItem, TaskNotice, TaskProgressEvent, TaskStatus, TaskStatusSnapshot,
};
use crate::state::{AppState, RedisSessionRuntimeHandle};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 任务事件的出口，每个 `TaskProgressEvent` 交给它。
///
/// 命令层把 `redis://task-progress` 的 `emit` 包成它注入进来（`commands/redis.rs` 的
/// `task_event_sink`），服务层不碰 `AppHandle`：没有窗口的 e2e 也能经 `start_*` 入口驱动整个任务，
/// 测试二进制也不必链接 WebView 的窗口消息入口。克隆任务（`clone_task`）用的是同一个出口。
pub type TaskEventSink = Arc<dyn Fn(TaskProgressEvent) + Send + Sync>;

pub type TaskCancelToken = Arc<AtomicBool>;

/// 暂停标志，与 `TaskCancelToken` 同一模式：注册表持有一份，任务循环轮询。
/// 为什么它不是一个 `TaskStatus`，见 `set_task_paused`。
pub type TaskPauseFlag = Arc<AtomicBool>;

/// 任务的三个计数，与 `TaskStatusSnapshot` 的 `processed` / `succeeded` / `failed` 一一对应。
///
/// 所有任务共用这三个数，不为某一个任务加字段去污染所有任务（`doc/backend/tasks.md`「进度口径」）。
/// 第三态——批量 TTL 的「未变更」、导出导入的「已跳过」——不单独记，是 `processed - succeeded - failed`
/// （`skipped`），前端照这个算。
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskCounts {
    pub processed: u64,
    pub succeeded: u64,
    pub failed: u64,
}

impl TaskCounts {
    /// 第三态：既不是成功也不是失败的那些。
    pub fn skipped(&self) -> u64 {
        self.processed
            .saturating_sub(self.succeeded)
            .saturating_sub(self.failed)
    }

    pub(super) fn succeed(&mut self) {
        self.processed += 1;
        self.succeeded += 1;
    }

    /// 第三态：只加 `processed`。
    pub(super) fn skip(&mut self) {
        self.processed += 1;
    }

    pub(super) fn fail(&mut self) {
        self.processed += 1;
        self.failed += 1;
    }

    pub(super) fn add(&mut self, other: TaskCounts) {
        self.processed += other.processed;
        self.succeeded += other.succeeded;
        self.failed += other.failed;
    }
}

/// 导出 / 导入 / 位图计数的计数。就是 `TaskCounts`，名字留给 `TransferEnd` 与 e2e。
pub type TransferCounts = TaskCounts;

/// 批量 TTL 一批的计数。就是 `TaskCounts`，名字留给 `apply_ttl_*` 与 e2e。
pub type BatchTtlProgress = TaskCounts;

/// 暂停等待的轮询间隔。与 Monitor / 订阅循环里已有的 100ms sleep 同一量级：
/// 恢复延迟人察觉不到，空转开销可忽略；等待期间取消照常即时生效。
const TASK_PAUSE_POLL_INTERVAL: Duration = Duration::from_millis(100);

pub async fn require_connection_name(state: &AppState, connection_id: &str) -> AppResult<String> {
    let sessions = state.sessions.lock().await;
    let session = sessions
        .get(connection_id)
        .ok_or_else(|| AppError::ConnectionNotFound(connection_id.into()))?;
    Ok(session.connection_name.clone())
}

pub(super) async fn require_session_runtime(
    state: &AppState,
    connection_id: &str,
) -> AppResult<RedisSessionRuntimeHandle> {
    let sessions = state.sessions.lock().await;
    sessions
        .get(connection_id)
        .map(|session| session.runtime.clone())
        .ok_or_else(|| AppError::ConnectionNotFound(connection_id.into()))
}

pub(super) async fn ensure_session_writable(
    state: &AppState,
    connection_id: &str,
    command: &str,
) -> AppResult<()> {
    let sessions = state.sessions.lock().await;
    let session = sessions
        .get(connection_id)
        .ok_or_else(|| AppError::ConnectionNotFound(connection_id.into()))?;
    if session.readonly {
        return Err(AppError::ReadonlyWriteRejected(command.into()));
    }
    Ok(())
}

/// 一个已登记任务的运行上下文：事件出口、任务 id、它所在的连接、取消与暂停标志。
///
/// `spawn_task` 登记任务后造好它，交给主循环。主循环的检查点、进度与结局都经它：
/// 每个方法先改注册表里的那条记录，再按改完的快照发事件。
pub(super) struct TaskCtx {
    sink: TaskEventSink,
    pub(super) state: AppState,
    pub(super) task_id: String,
    /// 任务所在的会话。Monitor / 订阅走专用连接，用不到它。
    pub(super) connection_id: String,
    pub(super) cancel: TaskCancelToken,
    /// 只有扫描任务等它（`wait_while_paused`）；每个任务都取一份，取它没有副作用。
    paused: TaskPauseFlag,
}

impl TaskCtx {
    pub(super) async fn attach(
        sink: TaskEventSink,
        state: &AppState,
        task_id: String,
        connection_id: String,
    ) -> AppResult<Self> {
        let cancel = task_cancel_token(state, &task_id).await?;
        let paused = task_pause_flag(state, &task_id).await?;
        Ok(Self {
            sink,
            state: state.clone(),
            task_id,
            connection_id,
            cancel,
            paused,
        })
    }

    pub(super) fn emit(&self, snapshot: &TaskStatusSnapshot, items: Vec<TaskEventItem>) {
        (self.sink)(progress_event(snapshot, items));
    }

    pub(super) fn cancel_requested(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// 检查点：取消已经到了就发取消快照、返回 `true`，调用方据此收手。
    pub(super) async fn stop_if_cancelled(&self) -> bool {
        if !self.cancel_requested() {
            return false;
        }
        self.emit_cancelled().await;
        true
    }

    /// 以取消收场：置已取消（已是终态则保持原样），发快照。
    pub(super) async fn emit_cancelled(&self) {
        if let Ok(snapshot) = cancel_task(&self.state, &self.task_id).await {
            self.emit(&snapshot, vec![]);
        }
    }

    /// 暂停中就等，恢复或取消就返回。只在扫描循环的页间调用 ——
    /// 不持有 executor 锁，暂停不影响同会话的交互命令。
    pub(super) async fn wait_while_paused(&self) {
        while self.paused.load(Ordering::SeqCst) && !self.cancel_requested() {
            tokio::time::sleep(TASK_PAUSE_POLL_INTERVAL).await;
        }
    }

    /// 记一次计数进度并发事件（`mark_task_counts`）。已取消的任务照样记数、照样发——
    /// 在途的那一批落地了，计数要对得上库里；已完成、已失败的不动，也不发。
    pub(super) async fn report(&self, counts: TaskCounts, items: Vec<TaskEventItem>) {
        if let Ok(snapshot) = mark_task_counts(&self.state, &self.task_id, counts).await {
            if matches!(
                snapshot.status,
                TaskStatus::Progress | TaskStatus::Cancelled
            ) {
                self.emit(&snapshot, items);
            }
        }
    }

    /// 扫描任务一页的进度：带这一页的 key 与近似进度，终态（含取消）不再发。
    /// 状态迁移与发事件在同一次持有注册表锁的过程中完成。
    pub(super) async fn report_keys(&self, update: KeyProgressUpdate, keys: Vec<KeyEntry>) {
        let mut tasks = self.state.tasks.lock().await;
        let Some(record) = tasks.get_mut(&self.task_id) else {
            return;
        };
        if let Some(event) = progress_event_for_key_record(record, update, keys) {
            (self.sink)(event);
        }
    }

    /// Monitor / 订阅收到一条：计数是收到的条数，快照仍在进行中才发——取消或结束之后到的不再发。
    pub(super) async fn report_stream_item(&self, received: u64, item: TaskEventItem) {
        if let Ok(snapshot) =
            mark_task_progress(&self.state, &self.task_id, received, received, 0, None).await
        {
            if snapshot.status == TaskStatus::Progress {
                self.emit(&snapshot, vec![item]);
            }
        }
    }

    /// 任务判失败并发事件。会话中途没了（`ConnectionNotFound`）也走这里：
    /// 失败原因只带句子（`mark_task_failed`），连接 id 不进快照。
    pub(super) async fn fail(&self, error: &AppError) {
        if let Ok(snapshot) = mark_task_failed(&self.state, &self.task_id, error).await {
            self.emit(&snapshot, vec![]);
        }
    }

    /// 终态不被覆盖的完成（`mark_task_completed`）：扫描、Monitor、订阅。
    pub(super) async fn complete(&self) {
        if let Ok(snapshot) = mark_task_completed(&self.state, &self.task_id).await {
            self.emit(&snapshot, vec![]);
        }
    }

    /// 以完成为准的完成（`mark_task_completed_with_notice`）：批量、导入导出、位图计数、内存分析。
    pub(super) async fn finish(&self, notice: Option<TaskNotice>, items: Vec<TaskEventItem>) {
        if let Ok(snapshot) =
            mark_task_completed_with_notice(&self.state, &self.task_id, notice).await
        {
            self.emit(&snapshot, items);
        }
    }
}

/// 登记任务、发首个事件（`Started` 快照，导入导出带上文件路径），把主循环交给运行时，
/// 立刻返回 `task_id`。
///
/// 各 `start_*` 在入口里做完自己的前置校验（只读、能力、参数、取连接名）再调它，
/// 校验不过的不登记任务。
pub(super) async fn spawn_task<Fut>(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    connection_name: String,
    task_type: String,
    first_items: Vec<TaskEventItem>,
    run: impl FnOnce(TaskCtx) -> Fut,
) -> AppResult<crate::models::TaskStarted>
where
    Fut: Future<Output = ()> + Send + 'static,
{
    let snapshot = register_task(state, connection_id.clone(), connection_name, task_type).await;
    let ctx = TaskCtx::attach(sink, state, snapshot.task_id.clone(), connection_id).await?;
    ctx.emit(&snapshot, first_items);
    tokio::spawn(run(ctx));
    Ok(crate::models::TaskStarted {
        task_id: snapshot.task_id,
    })
}

#[cfg(test)]
mod tests {
    use super::{require_connection_name, TransferCounts};
    use crate::error::AppError;
    use crate::models::{TaskNotice, TaskStatus};
    use crate::services::task::registry::{cancel_task, set_task_paused};
    use crate::services::task::test_support::{attached_ctx, only_event, take_events};
    use crate::state::AppState;
    use std::time::Duration;

    #[test]
    fn transfer_counts_derive_skipped_as_the_third_state() {
        let counts = TransferCounts {
            processed: 10,
            succeeded: 6,
            failed: 1,
        };
        assert_eq!(counts.skipped(), 3);
        assert_eq!(TransferCounts::default().skipped(), 0);
    }

    #[tokio::test]
    async fn starting_scan_task_requires_existing_connection() {
        let state = AppState::default();

        let err = require_connection_name(&state, "missing")
            .await
            .unwrap_err();

        assert_eq!(err.payload().code, "redis.connection_not_found");
    }

    /// 会话中途没了：失败原因是「连接已关闭」这句话，连接 id（`ConnectionNotFound` 的 detail）不进快照。
    #[tokio::test]
    async fn failed_scan_task_event_uses_failed_snapshot_and_message() {
        let state = AppState::default();
        let (ctx, events) = attached_ctx(&state, "load_all_keys").await;

        ctx.fail(&AppError::ConnectionNotFound("conn-1".into()))
            .await;

        let event = only_event(&events);
        assert_eq!(event.task_id, ctx.task_id);
        assert_eq!(event.connection_id, "conn-1");
        assert_eq!(event.connection_name, "local");
        assert_eq!(event.task_type, "load_all_keys");
        assert_eq!(event.status, TaskStatus::Failed);
        assert_eq!(event.message.as_deref(), Some("Connection is closed"));
        let Some(TaskNotice::Failed { error }) = &event.notice else {
            panic!("a failed task carries the error, got {:?}", event.notice);
        };
        assert_eq!(error.code, "redis.connection_not_found");
        assert_eq!(error.detail, None);
        assert!(event.items.is_empty());
    }

    /// 检查点与两种完成：取消后检查点收手并发取消快照；以完成为准的 `finish` 把取消盖成完成，
    /// 终态不被覆盖的 `complete` 保持取消。暂停中取消，等待立刻返回。
    #[tokio::test]
    async fn ctx_checkpoints_and_the_two_kinds_of_completion() {
        let state = AppState::default();

        let (ctx, events) = attached_ctx(&state, "batch_delete").await;
        assert!(!ctx.stop_if_cancelled().await);
        assert!(take_events(&events).is_empty());
        cancel_task(&state, &ctx.task_id).await.unwrap();
        assert!(ctx.stop_if_cancelled().await);
        let event = only_event(&events);
        assert_eq!(event.status, TaskStatus::Cancelled);
        ctx.finish(None, vec![]).await;
        let event = only_event(&events);
        assert_eq!(event.status, TaskStatus::Completed);

        let (ctx, events) = attached_ctx(&state, "search_keys").await;
        cancel_task(&state, &ctx.task_id).await.unwrap();
        ctx.complete().await;
        let event = only_event(&events);
        assert_eq!(event.status, TaskStatus::Cancelled);

        let (ctx, _events) = attached_ctx(&state, "search_keys").await;
        set_task_paused(&state, &ctx.task_id, true).await.unwrap();
        cancel_task(&state, &ctx.task_id).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), ctx.wait_while_paused())
            .await
            .expect("a cancel during the pause ends the wait");
    }

    #[tokio::test]
    async fn failed_event_uses_normalized_app_error_message() {
        let state = AppState::default();
        let (ctx, events) = attached_ctx(&state, "batch_delete").await;

        ctx.fail(&AppError::RedisCommandFailed("ERR wrongtype".into()))
            .await;

        let event = only_event(&events);
        assert_eq!(event.status, TaskStatus::Failed);
        assert_eq!(event.message.as_deref(), Some("Redis command failed"));
    }
}

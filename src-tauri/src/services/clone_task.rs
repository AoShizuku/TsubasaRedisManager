//! 单 Key 克隆：有界后台传输、独占连接、目标时钟校准与不可取消的提交阶段。
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{
    ClonePhase, CloneTaskSnapshot, ConnectionConfig, TaskEventItem, TaskNotice, TaskStarted,
    TaskStatus,
};
use crate::services::capabilities::{self, CapabilityId};
use crate::services::executor::PipelineTarget;
use crate::services::key_write::{
    fault, map_error, same_server, KeyExpiry, KeyWriteResult, MAX_DUMP_BYTES, RESTORE_SCRIPT,
    SNAPSHOT_SCRIPT,
};
use crate::services::redis_values::text_from_bytes;
use crate::services::task::{self, TaskEventSink};
use crate::services::{connection, key_type};
use crate::state::AppState;
use std::future::Future;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

// DUMP 不可流式读取；全应用只允许一份在途 payload，避免并发复制撑爆内存。
static TRANSFER_SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
const STAGE_TIMEOUT: Duration = Duration::from_secs(300);
/// 取消在提交之前获准时 `TaskCancelled` 的说明。克隆的 `cancelled` 阶段不带错误，前端看不到它。
const TARGET_NOT_WRITTEN: &str = "the target was not written";

/// 克隆的进展，任务快照与克隆快照说的是同一件事。
fn clone_notice(detail: &CloneTaskSnapshot) -> TaskNotice {
    TaskNotice::Clone {
        phase: detail.phase,
        bytes: detail.bytes,
        error: detail.error.clone(),
    }
}

struct Run {
    state: AppState,
    /// 不发事件时为 `None`：同步入口 `clone_inline`，以及调用方没给 sink 的 `start_clone_task`。
    sink: Option<TaskEventSink>,
    task_id: Option<String>,
    cancel: Arc<AtomicBool>,
    source: ConnectionConfig,
    target: ConnectionConfig,
    source_key: Vec<u8>,
    target_key: Vec<u8>,
    expiry: KeyExpiry,
}

impl Run {
    /// 推进阶段。句子由前端按 `phase`（`reading` 再看有没有 `bytes`）与 `error` 出，
    /// 这里只记事实；`message` 是英文兜底。见 doc/backend/key-write.md「克隆的阶段」。
    async fn report(
        &self,
        phase: ClonePhase,
        bytes: Option<u64>,
        key_type: Option<String>,
        error: Option<&AppError>,
    ) {
        let Some(id) = &self.task_id else { return };
        let detail = {
            let mut details = self.state.clone_tasks.lock().await;
            let Some(detail) = details.get_mut(id) else {
                return;
            };
            detail.phase = phase;
            if bytes.is_some() {
                detail.bytes = bytes;
            }
            if key_type.is_some() {
                detail.key_type = key_type;
            }
            detail.error_code = error.map(|e| e.code().as_str().to_string());
            detail.error = error.map(AppError::payload);
            detail.message = clone_notice(detail).fallback();
            detail.clone()
        };
        {
            let mut records = self.state.tasks.lock().await;
            if let Some(record) = records.get_mut(id) {
                record.status = match phase {
                    ClonePhase::Completed => TaskStatus::Completed,
                    ClonePhase::Cancelled => TaskStatus::Cancelled,
                    ClonePhase::Failed | ClonePhase::Uncertain => TaskStatus::Failed,
                    _ => TaskStatus::Progress,
                };
                record.total = Some(1);
                record.processed = u64::from(matches!(
                    phase,
                    ClonePhase::Completed | ClonePhase::Failed | ClonePhase::Uncertain
                ));
                record.succeeded = u64::from(phase == ClonePhase::Completed);
                record.failed =
                    u64::from(matches!(phase, ClonePhase::Failed | ClonePhase::Uncertain));
                record.notice = Some(clone_notice(&detail));
            }
        }
        if let (Some(sink), Ok(snapshot)) =
            (&self.sink, task::get_task_status(&self.state, id).await)
        {
            sink(task::progress_event(
                &snapshot,
                vec![TaskEventItem::Clone {
                    snapshot: Box::new(detail),
                }],
            ));
        }
    }

    async fn cancellable<T>(&self, future: impl Future<Output = AppResult<T>>) -> AppResult<T> {
        tokio::select! {
            result = tokio::time::timeout(STAGE_TIMEOUT, future) => result.map_err(|_| fault(ErrorCode::KeyReadTimeout))?,
            _ = async { loop {
                if self.cancel.load(Ordering::SeqCst) { break; }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }} => Err(AppError::TaskCancelled(TARGET_NOT_WRITTEN.into())),
        }
    }

    async fn commit(&self) -> AppResult<()> {
        if let Some(id) = &self.task_id {
            // 与 cancel_task 共用同一把锁，取消获准就不可能再进入目标写入。
            let mut records = self.state.tasks.lock().await;
            let record = records
                .get_mut(id)
                .ok_or_else(|| AppError::TaskNotFound(id.clone()))?;
            if record.cancel.load(Ordering::SeqCst) {
                return Err(AppError::TaskCancelled(id.clone()));
            }
            record.committing = true;
        } else if self.cancel.load(Ordering::SeqCst) {
            return Err(AppError::TaskCancelled(TARGET_NOT_WRITTEN.into()));
        }
        self.report(ClonePhase::Restoring, None, None, None).await;
        Ok(())
    }

    async fn transfer(&self) -> AppResult<KeyWriteResult> {
        let _permit = self
            .cancellable(async {
                TRANSFER_SLOT
                    .acquire()
                    .await
                    .map_err(|_| fault(ErrorCode::KeyUnavailable))
            })
            .await?;
        self.report(ClonePhase::Connecting, None, None, None).await;
        let (source, target) = self
            .cancellable(async {
                tokio::try_join!(
                    connection::open_transfer_runtime(&self.source),
                    connection::open_transfer_runtime(&self.target)
                )
            })
            .await?;
        // ACL 拒绝 COMMAND INFO 只意味着未知，最终由目标校验真实 payload。
        let mut probe = redis::pipe();
        probe.cmd("COMMAND").arg("INFO").arg("RESTORE");
        let probe = self
            .cancellable(async {
                target
                    .executor
                    .lock()
                    .await
                    .query_pipeline_raw(probe, PipelineTarget::Key(&self.target_key))
                    .await
            })
            .await?;
        if matches!(probe.first(), Some(redis::Value::Array(values)) if matches!(values.first(), Some(redis::Value::Nil)))
        {
            return Err(fault(ErrorCode::KeyUnsupported));
        }
        let mut clock = redis::cmd("EVAL");
        clock.arg("if redis.call('EXISTS', KEYS[1]) ~= 0 then return redis.error_reply('KEY_EXISTS') end return redis.call('TIME')").arg(1).arg(&self.target_key);
        let clock_reply = self
            .cancellable(async {
                target
                    .executor
                    .lock()
                    .await
                    .query_raw(clock)
                    .await
                    .map_err(map_error)
            })
            .await?;
        let (seconds, micros): (i64, i64) = redis::from_redis_value(clock_reply)
            .map_err(|e| AppError::RedisCommandFailed(e.to_string()))?;
        let target_clock = seconds * 1000 + micros / 1000;
        let target_received = Instant::now();
        self.report(ClonePhase::Reading, None, None, None).await;
        let mut command = redis::cmd("EVAL");
        command
            .arg(SNAPSHOT_SCRIPT)
            .arg(1)
            .arg(&self.source_key)
            .arg(MAX_DUMP_BYTES);
        let source_started = Instant::now();
        let reply = self
            .cancellable(async {
                source
                    .executor
                    .lock()
                    .await
                    .query_raw(command)
                    .await
                    .map_err(map_error)
            })
            .await?;
        let (key_type, dump, expires_at, ttl): (String, Vec<u8>, String, i64) =
            redis::from_redis_value(reply)
                .map_err(|e| AppError::RedisCommandFailed(e.to_string()))?;
        // 快照脚本回的是 `TYPE` 原文，与扫描、元信息同一处归一
        let key_type = key_type::normalize_key_type(key_type);
        let (mode, milliseconds) = self.expiry.args(true)?;
        let preserved = if same_server(&self.source, &self.target) {
            expires_at
        } else {
            translated_deadline(
                target_clock,
                source_started.duration_since(target_received),
                ttl,
            )?
            .to_string()
        };
        // 有了字节数，前端说「快照已读取，准备写入目标」
        self.report(
            ClonePhase::Reading,
            Some(dump.len() as u64),
            Some(key_type.clone()),
            None,
        )
        .await;
        let mut restore = redis::cmd("EVAL");
        restore
            .arg(RESTORE_SCRIPT)
            .arg(1)
            .arg(&self.target_key)
            .arg(dump)
            .arg(mode)
            .arg(milliseconds)
            .arg(preserved);
        self.commit().await?;
        // 提交后不 select 取消：网络超时不等于未写入，不自动重试。
        let result = tokio::time::timeout(STAGE_TIMEOUT, async {
            target
                .executor
                .lock()
                .await
                .query_raw_detailed(restore)
                .await
        })
        .await;
        match result {
            Err(_) => return Err(fault(ErrorCode::KeyOutcomeUnknown)),
            Ok(Err(error)) => return Err(restore_error(error)),
            Ok(Ok(_)) => {}
        }
        Ok(KeyWriteResult { key_type })
    }
}

/// 目标 TIME 接收时刻和源请求发出时刻均取保守下界。固定的目标绝对期限使
/// 下载、排队、上传耗时自然消耗 TTL，不依赖本机墙钟，也不重新开始倒计时。
fn translated_deadline(target_clock: i64, before_source: Duration, ttl: i64) -> AppResult<i64> {
    match ttl {
        -1 => Ok(0),
        0.. => Ok(target_clock + before_source.as_millis() as i64 + ttl),
        _ => Err(fault(ErrorCode::KeySourceMissing)),
    }
}

fn restore_error(error: redis::RedisError) -> AppError {
    if error.is_io_error() || error.is_timeout() || error.is_connection_dropped() {
        return fault(ErrorCode::KeyOutcomeInterrupted);
    }
    let message = error.to_string();
    if message.contains("DUMP payload")
        || message.contains("Bad data format")
        || message.contains("module data")
    {
        return fault(ErrorCode::KeyIncompatible);
    }
    map_error(AppError::from_redis("EVAL", &error))
}

async fn prepare(
    state: &AppState,
    source_id: &str,
    target_id: &str,
    source_key: &[u8],
    target_key: &[u8],
    expiry: KeyExpiry,
) -> AppResult<Run> {
    expiry.args(true)?;
    let sessions = state.sessions.lock().await;
    let source = sessions
        .get(source_id)
        .ok_or_else(|| AppError::ConnectionNotFound(source_id.into()))?;
    let target = sessions
        .get(target_id)
        .ok_or_else(|| AppError::ConnectionNotFound(target_id.into()))?;
    if target.readonly {
        return Err(AppError::ReadonlyWriteRejected("RESTORE".into()));
    }
    // 快照与恢复都是脚本。查的是用户的浏览会话 —— 传输走独立的 transfer runtime，
    // 它的能力表随用随弃，在那上面降级不会被界面看见。
    capabilities::require(&source.runtime, CapabilityId::Scripting)?;
    capabilities::require(&target.runtime, CapabilityId::Scripting)?;
    if same_server(&source.config, &target.config)
        && source.config.db.unwrap_or(0) == target.config.db.unwrap_or(0)
        && source_key == target_key
    {
        return Err(fault(ErrorCode::KeyInvalidTarget));
    }
    Ok(Run {
        state: state.clone(),
        sink: None,
        task_id: None,
        cancel: Arc::new(AtomicBool::new(false)),
        source: source.config.clone(),
        target: target.config.clone(),
        source_key: source_key.to_vec(),
        target_key: target_key.to_vec(),
        expiry,
    })
}

pub async fn get_clone_task(state: &AppState, task_id: &str) -> AppResult<CloneTaskSnapshot> {
    state
        .clone_tasks
        .lock()
        .await
        .get(task_id)
        .cloned()
        .ok_or_else(|| AppError::TaskNotFound(task_id.into()))
}

pub async fn start_clone_task(
    sink: Option<TaskEventSink>,
    state: &AppState,
    source_id: &str,
    target_id: &str,
    source_key: impl AsRef<[u8]>,
    target_key: impl AsRef<[u8]>,
    expiry: KeyExpiry,
) -> AppResult<TaskStarted> {
    let source_key = source_key.as_ref();
    let target_key = target_key.as_ref();
    let mut run = prepare(state, source_id, target_id, source_key, target_key, expiry).await?;
    let source_name = format!(
        "{} / db{}",
        task::require_connection_name(state, source_id).await?,
        run.source.db.unwrap_or(0)
    );
    let target_name = format!(
        "{} / db{}",
        task::require_connection_name(state, target_id).await?,
        run.target.db.unwrap_or(0)
    );
    let snapshot = task::register_task(
        state,
        target_id.into(),
        target_name.clone(),
        "clone_key".into(),
    )
    .await;
    let id = snapshot.task_id;
    state.clone_tasks.lock().await.insert(
        id.clone(),
        CloneTaskSnapshot {
            task_id: id.clone(),
            source_connection_id: source_id.into(),
            target_connection_id: target_id.into(),
            source_name,
            target_name,
            source_key: text_from_bytes(source_key),
            target_key: text_from_bytes(target_key),
            phase: ClonePhase::Queued,
            bytes: None,
            key_type: None,
            error_code: None,
            error: None,
            message: ClonePhase::Queued.fallback(false).into(),
        },
    );
    run.sink = sink;
    run.cancel = task::task_cancel_token(state, &id).await?;
    run.task_id = Some(id.clone());
    run.report(ClonePhase::Queued, None, None, None).await;
    tokio::spawn(async move {
        match run.transfer().await {
            Ok(result) => {
                run.report(ClonePhase::Completed, None, Some(result.key_type), None)
                    .await
            }
            Err(error) => {
                let phase = if matches!(error, AppError::TaskCancelled(_)) {
                    ClonePhase::Cancelled
                } else if matches!(
                    error.code(),
                    ErrorCode::KeyOutcomeUnknown | ErrorCode::KeyOutcomeInterrupted
                ) {
                    ClonePhase::Uncertain
                } else {
                    ClonePhase::Failed
                };
                // 取消不是错误：阶段本身就说清了「目标未写入」
                let error = (phase != ClonePhase::Cancelled).then_some(&error);
                run.report(phase, None, None, error).await;
            }
        }
    });
    Ok(TaskStarted { task_id: id })
}

pub(crate) async fn clone_inline(
    state: &AppState,
    source_id: &str,
    target_id: &str,
    source_key: &[u8],
    target_key: &[u8],
    expiry: KeyExpiry,
) -> AppResult<KeyWriteResult> {
    prepare(state, source_id, target_id, source_key, target_key, expiry)
        .await?
        .transfer()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_clock_translation_keeps_a_fixed_deadline() {
        let deadline = translated_deadline(10_000, Duration::from_millis(500), 2000).unwrap();
        assert_eq!(deadline, 12_500);
        assert_eq!(deadline - 11_000, 1500);
        assert_eq!(
            translated_deadline(99_000_000, Duration::from_secs(2), -1).unwrap(),
            0
        );
        assert!(translated_deadline(100, Duration::ZERO, -2).is_err());
    }
    #[tokio::test]
    async fn cancellation_does_not_claim_to_undo_committed_writes() {
        let state = AppState::default();
        let id = task::register_task(&state, "target".into(), "target".into(), "clone_key".into())
            .await
            .task_id;
        task::cancel_task(&state, &id).await.unwrap();
        assert!(state.tasks.lock().await[&id].cancel.load(Ordering::SeqCst));
        assert_ne!(state.tasks.lock().await[&id].status, TaskStatus::Cancelled);
        let config: ConnectionConfig =
            serde_json::from_str(r#"{"host":"127.0.0.1","port":6379}"#).unwrap();
        let mut run = Run {
            state: state.clone(),
            sink: None,
            task_id: Some(id.clone()),
            cancel: task::task_cancel_token(&state, &id).await.unwrap(),
            source: config.clone(),
            target: config,
            source_key: "source".into(),
            target_key: "target".into(),
            expiry: KeyExpiry::Persist,
        };
        assert!(run.commit().await.is_err());
        let id = task::register_task(&state, "target".into(), "target".into(), "clone_key".into())
            .await
            .task_id;
        run.task_id = Some(id.clone());
        run.cancel = task::task_cancel_token(&state, &id).await.unwrap();
        run.commit().await.unwrap();
        assert!(task::cancel_task(&state, &id).await.is_err());
        assert!(!state.tasks.lock().await[&id].cancel.load(Ordering::SeqCst));
    }
    #[test]
    fn a_write_timeout_is_reported_as_unknown_not_failed_or_cancelled() {
        let error = redis::RedisError::from(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "test response lost",
        ));
        // 连接中断与响应超时各有一句话，克隆阶段都判「结果待确认」（`start_clone_task`）
        assert_eq!(
            restore_error(error).code(),
            ErrorCode::KeyOutcomeInterrupted
        );
    }
}

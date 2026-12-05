import { t } from '@/i18n'
import type {
  AppErrorPayload,
  ClonePhase,
  CloneTaskSnapshot,
  TaskFailure,
  TaskNotice,
  TaskProgressEvent,
  TaskStatusSnapshot,
  UpdateCheckResult,
} from '@/types/ipc'
import { AppFault } from './invoke'

/*
 * 任务、克隆、更新检查的 `message` 在线上是英文兜底。这里按结构化的字段出当前语言的句子，
 * `src/api/` 在把快照交给调用方之前换上（`localize*`）：调用方拿到的 `message` 就是给人看的那句话，
 * 在收到的那一刻定型，同已经弹出的 toast 一样不随切换改变。见 doc/backend/tasks.md「完成摘要与失败原因」。
 */

function errorText(error: AppErrorPayload): string {
  return new AppFault(error).text
}

/** 第一条失败：位置 + 原因。原因是外部原文时原样给出。 */
function failureText(failure: TaskFailure): string {
  const reason =
    failure.reason.kind === 'raw'
      ? failure.reason.text
      : failure.reason.kind === 'error'
        ? errorText(failure.reason.error)
        : t.tasks.skippedInTransaction
  if (failure.line !== null) return t.tasks.atLine(failure.line, reason)
  if (failure.bytes !== null) return t.tasks.atBytes(failure.bytes[0], failure.bytes[1], reason)
  return reason
}

function withFailure(summary: string, failure: TaskFailure | null): string {
  return failure ? t.common.withDetail(summary, failureText(failure)) : summary
}

/** 克隆的阶段说明：失败与待确认说的是那个错误；`reading` 有了字节数就是「快照已读取」。 */
export function cloneText(phase: ClonePhase, bytes: number | null, error: AppErrorPayload | null): string {
  if ((phase === 'failed' || phase === 'uncertain') && error) return errorText(error)
  if (phase === 'reading' && bytes !== null) return t.tasks.clone.snapshotRead
  return t.tasks.clone[phase]
}

export function taskNoticeText(notice: TaskNotice): string {
  switch (notice.kind) {
    case 'failed':
      return errorText(notice.error)
    case 'matched':
      return t.tasks.matched(notice.keys)
    case 'ttlApplied':
      return t.tasks.ttlApplied(notice.succeeded, notice.unchanged, notice.failed)
    case 'exported':
      return withFailure(t.tasks.exported(notice.succeeded, notice.skipped, notice.failed), notice.firstFailure)
    case 'importedKeys':
      return withFailure(t.tasks.importedKeys(notice.succeeded, notice.skipped, notice.failed), notice.firstFailure)
    case 'importedCommands':
      return withFailure(t.tasks.importedCommands(notice.failed), notice.firstFailure)
    case 'bitCountIncomplete':
      return withFailure(t.tasks.bitCountIncomplete(notice.failed, notice.chunks), notice.firstFailure)
    case 'clone':
      return cloneText(notice.phase, notice.bytes, notice.error)
    case 'cloneCancelling':
      return t.tasks.clone.cancelling
  }
}

export function localizeTaskSnapshot(snapshot: TaskStatusSnapshot): TaskStatusSnapshot {
  return { ...snapshot, message: snapshot.notice ? taskNoticeText(snapshot.notice) : null }
}

export function localizeCloneSnapshot(snapshot: CloneTaskSnapshot): CloneTaskSnapshot {
  return { ...snapshot, message: cloneText(snapshot.phase, snapshot.bytes, snapshot.error) }
}

/**
 * task-progress 是高频频道（Monitor 一秒上千条）：没有那句话、也不是克隆的事件原样放过，不复制。
 */
export function localizeTaskEvent(event: TaskProgressEvent): TaskProgressEvent {
  if (!event.notice && event.taskType !== 'clone_key') return event
  return {
    ...event,
    message: event.notice ? taskNoticeText(event.notice) : null,
    items: event.items.map((item) =>
      item.type === 'clone' ? { type: 'clone', snapshot: localizeCloneSnapshot(item.snapshot) } : item,
    ),
  }
}

/** 标题已经按 `status` 说清了，这里只补失败的原因；没有要补的为 null。 */
export function localizeUpdateCheck(result: UpdateCheckResult): UpdateCheckResult {
  return { ...result, message: result.failure ? t.update[result.failure] : null }
}

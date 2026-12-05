import { afterEach, describe, expect, it } from 'vitest'
import { setLocale } from '@/i18n'
import type { AppErrorPayload, CloneTaskSnapshot, TaskProgressEvent, TaskStatusSnapshot } from '@/types/ipc'
import { cloneText, localizeTaskEvent, localizeTaskSnapshot, localizeUpdateCheck, taskNoticeText } from './notices'

function error(code: string, args: AppErrorPayload['args'] = {}, detail: string | null = null): AppErrorPayload {
  return { code, message: 'English fallback', args, detail, cause: null, recoverable: true }
}

describe('任务快照上的那句话', () => {
  afterEach(() => setLocale('zh-CN'))

  it('完成摘要按 kind 出句子，第一条失败接在后面', () => {
    expect(taskNoticeText({ kind: 'matched', keys: 12431 })).toBe('命中 12,431 个 Key')
    expect(taskNoticeText({ kind: 'ttlApplied', succeeded: 87, unchanged: 11, failed: 0 })).toBe(
      '已设置 87 个 Key 的过期时间，未变更 11 个',
    )
    expect(
      taskNoticeText({
        kind: 'importedKeys',
        succeeded: 3,
        skipped: 0,
        failed: 2,
        firstFailure: {
          line: 7,
          bytes: null,
          reason: { kind: 'raw', text: 'ERR DUMP payload version or checksum are wrong' },
        },
      }),
    ).toBe('已导入 3 个 Key，失败 2 个：第 7 行：ERR DUMP payload version or checksum are wrong')
    expect(
      taskNoticeText({
        kind: 'importedCommands',
        failed: 1,
        firstFailure: {
          line: 3,
          bytes: null,
          reason: { kind: 'error', error: error('redis.cli_command_rejected', { command: 'SELECT', rule: 'dbSwitch' }) },
        },
      }),
    ).toBe(
      '1 条命令执行失败：第 3 行：`SELECT` 会让整个会话换库，已打开的标签页会跟着读写别的库，已拦下。切库请在侧栏展开对应 DB',
    )
    expect(
      taskNoticeText({
        kind: 'bitCountIncomplete',
        failed: 1,
        chunks: 4,
        firstFailure: { line: null, bytes: [1048576, 2097151], reason: { kind: 'raw', text: 'NOPERM' } },
      }),
    ).toBe('4 块中有 1 块计数失败，结果不完整：字节 1048576-2097151：NOPERM')
  })

  it('失败说的是那个错误', () => {
    expect(taskNoticeText({ kind: 'failed', error: error('redis.connection_not_found') })).toBe('连接已关闭')
  })

  it('克隆按阶段出句子，读完快照与读取中是两句', () => {
    expect(cloneText('reading', null, null)).toBe('正在读取完整快照')
    expect(cloneText('reading', 2048, null)).toBe('快照已读取，准备写入目标')
    expect(cloneText('uncertain', 2048, error('redis.key_outcome_unknown'))).toBe(
      '目标写入响应超时，结果待确认；请检查目标 Key',
    )
    expect(cloneText('failed', null, error('redis.command_failed', {}, 'OOM command not allowed'))).toBe(
      'Redis 命令执行失败：OOM command not allowed',
    )
    expect(taskNoticeText({ kind: 'cloneCancelling' })).toBe('正在取消克隆，目标尚未写入')
  })

  it('快照与事件的 message 换成当前语言；高频的无话事件原样放过', () => {
    const snapshot = {
      taskId: 't',
      status: 'completed',
      message: 'Matched 3 keys',
      notice: { kind: 'matched', keys: 3 },
    } as TaskStatusSnapshot
    expect(localizeTaskSnapshot(snapshot).message).toBe('命中 3 个 Key')

    const monitor = { taskType: 'monitor', notice: null, message: null, items: [] } as unknown as TaskProgressEvent
    expect(localizeTaskEvent(monitor)).toBe(monitor)

    const clone = {
      phase: 'queued',
      bytes: null,
      error: null,
      message: 'Waiting for the transfer queue',
    } as CloneTaskSnapshot
    const event = {
      taskType: 'clone_key',
      notice: { kind: 'clone', phase: 'queued', bytes: null, error: null },
      message: 'Waiting for the transfer queue',
      items: [{ type: 'clone', snapshot: clone }],
    } as unknown as TaskProgressEvent
    const localized = localizeTaskEvent(event)
    expect(localized.message).toBe('等待传输队列')
    expect(localized.items[0]).toEqual({ type: 'clone', snapshot: { ...clone, message: '等待传输队列' } })
  })

  it('更新检查只补失败的原因', () => {
    const base = { status: 'failed', currentVersion: '0.2.0', latestVersion: null, releaseUrl: null } as const
    expect(localizeUpdateCheck({ ...base, failure: 'missingVersion', message: 'x' }).message).toBe('更新信息里没有版本号')
    expect(localizeUpdateCheck({ ...base, status: 'notConfigured', failure: null, message: 'x' }).message).toBeNull()
  })

  it('英文界面', () => {
    setLocale('en')
    expect(taskNoticeText({ kind: 'matched', keys: 1 })).toBe('Matched 1 key')
    expect(
      taskNoticeText({
        kind: 'exported',
        succeeded: 87,
        skipped: 13,
        failed: 2,
        firstFailure: { line: null, bytes: null, reason: { kind: 'raw', text: 'NOPERM no dump' } },
      }),
    ).toBe('Exported 87 keys, 13 skipped (no longer exist), 2 failed: NOPERM no dump')
    expect(
      taskNoticeText({
        kind: 'importedCommands',
        failed: 4,
        firstFailure: { line: 1, bytes: null, reason: { kind: 'skippedInTransaction' } },
      }),
    ).toBe('4 commands failed: Line 1: Its transaction block (MULTI) was blocked, so this line did not run')
    expect(cloneText('restoring', 1, null)).toBe('Writing the target; waiting for the server to confirm')
  })
})

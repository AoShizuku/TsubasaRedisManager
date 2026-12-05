/**
 * 后台任务、克隆、导入的进度与结果消息：按 `TaskNotice.kind` 与克隆的 `phase` 出句子（`api/notices.ts`）。
 * 失败原因（`TaskNotice.failed`）是错误，走 `errors`。
 */
import { count } from '../helpers'

/** 计数为 0 的部分不说。 */
function parts(items: [n: number, text: string][]): string {
  return items
    .filter(([n]) => n > 0)
    .map(([, text]) => text)
    .join('，')
}

export default {
  /** 试算的结果。 */
  matched: (keys: number) => `命中 ${count(keys)} 个 Key`,
  ttlApplied: (succeeded: number, unchanged: number, failed: number) =>
    [
      `已设置 ${count(succeeded)} 个 Key 的过期时间`,
      parts([
        [unchanged, `未变更 ${count(unchanged)} 个`],
        [failed, `失败 ${count(failed)} 个`],
      ]),
    ]
      .filter(Boolean)
      .join('，'),
  exported: (succeeded: number, skipped: number, failed: number) =>
    [
      `已导出 ${count(succeeded)} 个 Key`,
      parts([
        [skipped, `跳过 ${count(skipped)} 个（已不存在）`],
        [failed, `失败 ${count(failed)} 个`],
      ]),
    ]
      .filter(Boolean)
      .join('，'),
  importedKeys: (succeeded: number, skipped: number, failed: number) =>
    [
      `已导入 ${count(succeeded)} 个 Key`,
      parts([
        [skipped, `跳过 ${count(skipped)} 个（已存在，未覆盖）`],
        [failed, `失败 ${count(failed)} 个`],
      ]),
    ]
      .filter(Boolean)
      .join('，'),
  importedCommands: (failed: number) => `${count(failed)} 条命令执行失败`,
  bitCountIncomplete: (failed: number, chunks: number) =>
    `${count(chunks)} 块中有 ${count(failed)} 块计数失败，结果不完整`,
  /** 第一条失败在文件里的位置，接在摘要后面。 */
  atLine: (line: number, reason: string) => `第 ${count(line)} 行：${reason}`,
  /** 位图计数失败的那一块。字节偏移是数据，不加千分位。 */
  atBytes: (start: number, end: number, reason: string) => `字节 ${start}-${end}：${reason}`,
  skippedInTransaction: '所在的事务块（MULTI）已被拦下，这一行没有执行',
  /** 克隆的阶段，按 `CloneTaskSnapshot.phase`。 */
  clone: {
    queued: '等待传输队列',
    connecting: '正在连接并检查目标',
    reading: '正在读取完整快照',
    /** `reading` 且已经有了字节数。 */
    snapshotRead: '快照已读取，准备写入目标',
    restoring: '正在写入目标，等待服务器确认',
    completed: '已克隆 Key',
    cancelled: '已取消克隆，目标未写入',
    /** 失败与待确认平时说的是那个错误；没有错误时才用这两句。 */
    failed: '克隆失败',
    uncertain: '结果待确认，请检查目标 Key',
    /** 取消已获准、传输还没停下。 */
    cancelling: '正在取消克隆，目标尚未写入',
  },
} as const

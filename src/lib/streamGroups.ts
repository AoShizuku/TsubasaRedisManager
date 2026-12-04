import type { AppFault } from '@/api/invoke'
import { base64Of } from './redisText'
import { formatDuration } from './format'
import type { StreamGroup, StreamPendingSummary } from '@/types/ipc'

/**
 * Stream 消费组页的纯函数与共享类型。见 doc/frontend/stream-viewer.md「消费组页」。
 */

/**
 * `XINFO GROUPS` 的读取结论。「没有消费组」与「读不到消费组」必须分开：条目页删除与裁剪的警告
 * 靠它判断会不会让待确认消息悬空，读不到时说「没有」就是在替用户担保一件不知道的事。
 * 状态归 StreamViewer（删除、裁剪前要重读），消费组页只读它。
 */
export type GroupsState =
  | { status: 'loading' }
  | { status: 'ok'; groups: StreamGroup[] }
  | { status: 'error'; fault: AppFault }

/** 组被别处删掉。`XPENDING` 对已不存在的 key 回的也是它，见 doc/backend/ipc-contract.md「Stream 消费组读取」。 */
export const STREAM_NO_GROUP = 'redis.stream_no_group'
/** key 被别处删掉（`XINFO` 报的）。 */
export const STREAM_KEY_MISSING = 'redis.stream_key_missing'

/** 每页读多少条 PEL 明细。后端上限 `MAX_STREAM_PENDING_COUNT` 是 1000。 */
export const PENDING_PAGE = 200

/**
 * `XNACK FATAL` 把投递次数置为 `LLONG_MAX`，它超出 JS 安全整数，到前端已经失真。
 * 正常的投递次数离这个量级差得很远，所以「达到安全整数上限」就是这个标记。
 */
export function isFatalDeliveries(deliveries: number): boolean {
  return deliveries >= Number.MAX_SAFE_INTEGER
}

/**
 * 消费者「未活跃」列（`XINFO CONSUMERS` 的 `inactive`）。
 * `null` = 回复里没有这一项（老服务端），`-1` = 建出来之后从未成功交互过。
 */
export function formatInactive(inactiveMs: number | null): string {
  if (inactiveMs === null) return '—'
  if (inactiveMs < 0) return '从未'
  return formatDuration(inactiveMs)
}

/**
 * 当前筛选下 PEL 一共多少条；算不出时 `null`。
 *
 * 只按持有者筛时，汇总里有每个消费者持有的条数；按闲置时间筛时没有命令能直接回答，
 * 只能读完才知道，所以不给数字而不是给一个错的。
 */
export function pendingTotal(
  summary: StreamPendingSummary | null,
  holderBase64: string | null,
  minIdleMs: number | null,
): number | null {
  if (!summary || minIdleMs !== null) return null
  if (holderBase64 === null) return summary.count
  return summary.consumers.find((consumer) => base64Of(consumer.name) === holderBase64)?.count ?? 0
}

/** 最小闲置时间的单位。内部一律毫秒（`XPENDING … IDLE` 的单位）。 */
export const IDLE_UNITS = [
  { value: 1_000, label: '秒' },
  { value: 60_000, label: '分钟' },
  { value: 3_600_000, label: '小时' },
] as const

export type IdleFilter = { ok: true; ms: number | null } | { ok: false; reason: string }

/**
 * 最小闲置时间输入框 → 毫秒。空或 0 = 不筛（`IDLE 0` 与不带 `IDLE` 等价，少发一个参数）。
 * 只认非负整数：小数、负数、科学计数法都拒绝，不替用户猜。
 */
export function parseIdleFilter(text: string, unitMs: number): IdleFilter {
  const trimmed = text.trim()
  if (trimmed === '') return { ok: true, ms: null }
  if (!/^[0-9]+$/.test(trimmed)) return { ok: false, reason: '闲置时间要填非负整数' }
  const ms = Number(trimmed) * unitMs
  if (!Number.isSafeInteger(ms)) return { ok: false, reason: '闲置时间太大' }
  return { ok: true, ms: ms === 0 ? null : ms }
}

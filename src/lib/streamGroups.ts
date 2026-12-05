import type { AppFault } from '@/api/invoke'
import { t } from '@/i18n'
import { base64Of } from './redisText'
import { formatDuration } from './format'
import {
  compareStreamIds,
  outcomeLevel,
  parseStreamId,
  type OutcomeCounts,
  type OutcomeNote,
  type RefPolicyOption,
} from './streamWrite'
import type { StreamGroup, StreamNackMode, StreamPendingEntry, StreamPendingSummary } from '@/types/ipc'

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
/** key 被别处删掉（`XINFO` 与 `XGROUP` 各子命令报的）。 */
export const STREAM_KEY_MISSING = 'redis.stream_key_missing'
/** 建组撞上同名组（`BUSYGROUP`）。 */
export const STREAM_GROUP_EXISTS = 'redis.stream_group_exists'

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
 * 被 `XNACK` 释放过、还没被人认领的条目：最后投递时间被置 0，`XPENDING` 的闲置回 -1，持有者是空串。
 * 正常的闲置不会是负数，所以负数就是这个状态。
 */
export function isReleasedEntry(entry: Pick<StreamPendingEntry, 'idleMs'>): boolean {
  return entry.idleMs < 0
}

/**
 * 消费者「未活跃」列（`XINFO CONSUMERS` 的 `inactive`）。
 * `null` = 回复里没有这一项（老服务端），`-1` = 建出来之后从未成功交互过。
 */
export function formatInactive(inactiveMs: number | null): string {
  if (inactiveMs === null) return '—'
  if (inactiveMs < 0) return t.streamGroups.inactiveNever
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

/**
 * 最小闲置时间的单位。内部一律毫秒（`XPENDING` 回的闲置、`XCLAIM` 的 min-idle 都是毫秒）。
 * `label` 是函数：模块顶层的文案表在渲染时才取，切换语言才跟着变。
 */
export const IDLE_UNITS = [
  { value: 1_000, label: () => t.streamGroups.idleUnit.seconds },
  { value: 60_000, label: () => t.streamGroups.idleUnit.minutes },
  { value: 3_600_000, label: () => t.streamGroups.idleUnit.hours },
] as const

export type IdleFilter = { ok: true; ms: number | null } | { ok: false; reason: string }

/**
 * 最小闲置时间输入框 → 毫秒。空或 0 = 不筛（闲置至少 0 就是全部，后端也按不筛处理）。
 * 只认非负整数：小数、负数、科学计数法都拒绝，不替用户猜。
 */
export function parseIdleFilter(text: string, unitMs: number): IdleFilter {
  const trimmed = text.trim()
  if (trimmed === '') return { ok: true, ms: null }
  if (!/^[0-9]+$/.test(trimmed)) return { ok: false, reason: t.streamGroups.parse.idleNotInteger }
  const ms = Number(trimmed) * unitMs
  if (!Number.isSafeInteger(ms)) return { ok: false, reason: t.streamGroups.parse.idleTooLarge }
  return { ok: true, ms: ms === 0 ? null : ms }
}

/* ── 确认与认领 ───────────────────────────────────────── */

/** 一次确认 / 认领最多带的 ID 数，与后端 `values::MAX_STREAM_BATCH_IDS` 相同。勾选只来自已加载的行。 */
export const MAX_PEL_WRITE_IDS = 10_000

/**
 * 这些错误在发出任何 XACK / XCLAIM / XAUTOCLAIM / XNACK / XACKDEL 之前就被拒了（能力不足要么是入口守卫拦下，
 * 要么是服务端不认这条命令），服务端什么都没变，表仍然准确，不必重读。
 * 其余失败（含中途失败、超时）都可能已经写了一部分，要整体重读。
 */
export const REJECTED_BEFORE_PEL_WRITE: ReadonlySet<string> = new Set([
  'redis.stream_too_many_ids',
  'redis.stream_invalid_id',
  'redis.stream_invalid_consumer',
  'redis.stream_invalid_count',
  'redis.capability_unsupported',
  'redis.readonly_write_rejected',
  'redis.connection_not_found',
])

/** 认领的目标消费者：发给后端的 `base64` 与界面上的显示名。 */
export interface ConsumerTarget {
  base64: string
  label: string
}

/**
 * 勾选的全是已释放的消息时，认领对话框默认的最小闲置：1 天。
 *
 * 已释放的最后投递时间是 0，服务端按「现在 − 0」算闲置（几十年），不超过它的任何最小闲置都认领得到；
 * 而在这期间被别人认领了的，闲置随之清零、远小于 1 天，不会被抢过来 —— 乐观检查照样成立
 * （Redis 8.12 e2e 实测：同一条第二次以 1 天认领不到）。
 */
export const RELEASED_CLAIM_IDLE_MS = 86_400_000

/**
 * 认领对话框默认的最小闲置时间：勾选行里读取时看到的最小闲置。
 * 闲置只会增长，除非消息被重新投递或被别人认领；用它认领等于「只认领我看到之后没人动过的」。
 *
 * 已释放的行（闲置 -1）不参与取最小值：把它当 0 会让默认变成 0，检查就失效了；它们本身不论这个值
 * 都认领得到。全是已释放的时候用 `RELEASED_CLAIM_IDLE_MS`。
 */
export function minIdleOf(entries: readonly StreamPendingEntry[]): number {
  if (!entries.length) return 0
  let min: number | null = null
  for (const entry of entries) {
    if (!isReleasedEntry(entry) && (min === null || entry.idleMs < min)) min = entry.idleMs
  }
  return min ?? RELEASED_CLAIM_IDLE_MS
}

export type ClaimIdle = { ok: true; ms: number } | { ok: false; reason: string }

/** 认领的最小闲置时间（毫秒）。只认非负整数；0 = 不论闲置多久都认领。 */
export function parseClaimIdle(text: string): ClaimIdle {
  const trimmed = text.trim()
  if (!/^[0-9]+$/.test(trimmed)) return { ok: false, reason: t.streamGroups.parse.claimIdleNotInteger }
  const ms = Number(trimmed)
  if (!Number.isSafeInteger(ms)) return { ok: false, reason: t.streamGroups.parse.minIdleTooLarge }
  return { ok: true, ms }
}

/** 确认数少于勾选数时，差额是怎么来的。XACK 只认 PEL 里还在的。 */
export function ackShortfallNote(missing: number): string | null {
  if (missing <= 0) return null
  return t.streamGroups.shortfall.ack(missing)
}

/**
 * 认领到的少于勾选数时，差额是怎么来的：XCLAIM 不认领不在 PEL 里的、闲置不足最小闲置时间的，
 * 新服务端也不认领条目已被删除的（并顺手从 PEL 清掉）。
 */
export function claimShortfallNote(missing: number): string | null {
  if (missing <= 0) return null
  return t.streamGroups.shortfall.claim(missing)
}

/* ── 恢复：批量认领闲置消息（XAUTOCLAIM）与释放（XNACK） ── */

/** 一次批量认领最多认领的条数，与后端 `values::MAX_AUTOCLAIM_LIMIT` 相同。 */
export const MAX_AUTOCLAIM_LIMIT = 10_000
/** 批量认领的游标回到它表示 PEL 扫完了；也是从头扫的起点。 */
export const AUTOCLAIM_DONE = '0-0'

/**
 * 批量认领的最小闲置时间 → 毫秒。**必填**：0 会把正在被处理的消息也抢过来，要用户自己写出来；
 * 只认非负整数，同 `parseIdleFilter`。
 */
export function parseMinIdle(text: string, unitMs: number): ClaimIdle {
  const trimmed = text.trim()
  if (trimmed === '') return { ok: false, reason: t.streamGroups.parse.minIdleRequired }
  if (!/^[0-9]+$/.test(trimmed)) return { ok: false, reason: t.streamGroups.parse.minIdleNotInteger }
  const ms = Number(trimmed) * unitMs
  if (!Number.isSafeInteger(ms)) return { ok: false, reason: t.streamGroups.parse.minIdleTooLarge }
  return { ok: true, ms }
}

export type AutoclaimLimit = { ok: true; value: number } | { ok: false; reason: string }

/** 最多认领条数：1 … `MAX_AUTOCLAIM_LIMIT` 的整数。 */
export function parseAutoclaimLimit(text: string): AutoclaimLimit {
  const trimmed = text.trim()
  const reason = t.streamGroups.parse.limitRange(MAX_AUTOCLAIM_LIMIT)
  if (!/^[0-9]+$/.test(trimmed)) return { ok: false, reason }
  const value = Number(trimmed)
  if (value < 1 || value > MAX_AUTOCLAIM_LIMIT) return { ok: false, reason }
  return { ok: true, value }
}

/**
 * 释放的三种模式，只差在投递次数。文案方向见 doc/frontend/stream-viewer.md「释放」：
 * 按投递次数判断死信的消费者看到的是投递次数，所以每一项都写出它变成多少。
 * 文案在词典 `streamGroups.nackModes`，`label` / `effect` 是函数，渲染时才取。
 */
export const NACK_MODES: readonly { value: StreamNackMode; label: () => string; effect: () => string }[] = (
  ['silent', 'fail', 'fatal'] as const
).map((value) => ({
  value,
  label: () => t.streamGroups.nackModes[value].label,
  effect: () => t.streamGroups.nackModes[value].effect,
}))

/** 释放数少于勾选数时，差额是怎么来的。XNACK 只认 PEL 里还在的（已经释放过的照样计）。 */
export function nackShortfallNote(missing: number): string | null {
  if (missing <= 0) return null
  return t.streamGroups.shortfall.nack(missing)
}

/**
 * 待确认消息「确认并删除…」的三种策略（XACKDEL）。这个组里一律先确认，三者只差在条目删不删、
 * **其他组**的引用怎么办，所以文案都写对其他组的影响。
 *
 * 默认 `acked`：三者里唯一不动其他组的 —— 别的组还没处理完的消息既不会悬空，也不会被一并丢弃。
 * 是函数而不是常量：选项的文案在调用时按当前语言取，对话框放进 `computed`。
 */
export function ackRefPolicies(): RefPolicyOption[] {
  return (['acked', 'keepRef', 'delRef'] as const).map((value) => ({
    value,
    label: t.streamGroups.ackRefPolicies[value].label,
    effect: t.streamGroups.ackRefPolicies[value].effect,
  }))
}

/**
 * 确认并删除（XACKDEL）之后的通知。`deleted` 与 `referenced` 都在这个组里确认掉了，
 * `missing` 是这个组的待确认列表里本来就没有：既没确认也没删。
 */
export function ackDeleteNote(counts: OutcomeCounts): OutcomeNote {
  const text = t.streamGroups.ackDeleteNote
  const acked = counts.deleted + counts.referenced
  const parts: string[] = []
  if (counts.referenced) parts.push(text.referenced(counts.referenced))
  if (counts.missing) parts.push(text.missing(counts.missing))
  return {
    level: outcomeLevel(counts),
    title: counts.referenced ? text.titleKept(acked, counts.deleted) : text.title(counts.deleted),
    detail: parts.length ? parts.join(t.streamGroups.sentenceGap) : undefined,
  }
}

/* ── 组管理 ───────────────────────────────────────────── */

/**
 * 这些错误在发出 XGROUP 之前就被拒了，服务端什么都没变，不必重读。
 * 其余失败（含超时：命令可能已经执行）都要重读组表。
 */
export const REJECTED_BEFORE_GROUP_WRITE: ReadonlySet<string> = new Set([
  'redis.stream_invalid_id',
  'redis.stream_invalid_group',
  'redis.readonly_write_rejected',
  'redis.connection_not_found',
])

/**
 * 建组起点与读取位置的三种选法：末尾（`$`）、开头（`0`）、指定的完整 ID。
 * 后端也收这三种形态，见 doc/backend/ipc-contract.md「Stream 组管理」。
 */
export type GroupPosition = { kind: 'tail' } | { kind: 'head' } | { kind: 'id'; id: string }

/** 发给后端的位置参数。 */
export function positionArg(position: GroupPosition): string {
  if (position.kind === 'tail') return '$'
  if (position.kind === 'head') return '0'
  return position.id
}

/**
 * 读取位置从 `current`（组的 last-delivered-id）改到 `target` 会怎样：
 *
 * - `back`：往回调，之间的消息会重新投递给这个组；
 * - `forward`：往前调，之间的消息这个组再也收不到；
 * - `same`：不变；
 * - `tail`：`$` 的落点是服务端的 last-generated-id，前端不知道它，只知道不会往回；
 * - `unknown`：当前位置认不出来（不该发生，服务端回的总是完整 ID），不替它猜方向。
 */
export type PositionEffect = 'back' | 'forward' | 'same' | 'tail' | 'unknown'

export function readPositionEffect(current: string, target: GroupPosition): PositionEffect {
  if (target.kind === 'tail') return 'tail'
  const parsed = parseStreamId(current)
  if (!parsed.ok) return 'unknown'
  const order = compareStreamIds(target.kind === 'head' ? '0-0' : target.id, parsed.value)
  if (order < 0) return 'back'
  return order > 0 ? 'forward' : 'same'
}

/** 组表里字节与 `base64` 相同的组；建组前据此提示重名（服务端照样会拒，这里只是早说）。 */
export function groupNamed(groups: readonly StreamGroup[], base64: string): StreamGroup | null {
  return groups.find((group) => base64Of(group.name) === base64) ?? null
}

/* ── 句中标记 ─────────────────────────────────────────── */

/**
 * 词典条目里的一段：`text` 原样作文本，`b` 加粗，`code` 等宽，`input` 是输入框的位置（`text` 为空）。
 * 见 `src/i18n/zh/streamGroups.ts` 顶部注释。
 */
export interface MarkupPart {
  kind: 'text' | 'b' | 'code' | 'input'
  text: string
}

const MARKUP = /\{(b|code)\}([\s\S]*?)\{\/\1\}|\{input\}/g

/**
 * 把带 `{b}…{/b}`、`{code}…{/code}`、`{input}` 的整句切成段，渲染时用（`StreamGroupsMarkup`）。
 * 句子在词典里始终是一个条目，语序与标点由词典决定；这里只认标记，不拼接。
 * 认不出的花括号（没配对、不认识的名字）原样当文本。
 */
export function markupParts(text: string): MarkupPart[] {
  const parts: MarkupPart[] = []
  let last = 0
  for (const match of text.matchAll(MARKUP)) {
    if (match.index > last) parts.push({ kind: 'text', text: text.slice(last, match.index) })
    const kind = match[1] as 'b' | 'code' | undefined
    parts.push(kind ? { kind, text: match[2] ?? '' } : { kind: 'input', text: '' })
    last = match.index + match[0].length
  }
  if (last < text.length) parts.push({ kind: 'text', text: text.slice(last) })
  return parts
}

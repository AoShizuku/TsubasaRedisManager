import { encodeDraft, MAX_INITIAL_ROWS, type InitialRow } from './keyCreation'
import { t } from '@/i18n'
import type { StreamDeleteOutcome, StreamFieldInput, StreamRefPolicy } from '@/types/ipc'

/**
 * Stream 写路径（XADD / XTRIM / 带引用策略的删除）的纯函数：ID 格式校验、MAXLEN 试算、XADD 后的插入位置、
 * 引用策略的选项与逐 ID 结局的计数。见 doc/frontend/stream-viewer.md「追加消息」「裁剪」「删除勾选的条目」。
 */

/** Stream ID 两段都是 u64，超过 JS 安全整数，一律用 BigInt 比较。 */
export const STREAM_ID_PART_MAX = 18446744073709551615n
/** MAXLEN 的上限是服务端的 long long。 */
export const MAXLEN_MAX = 9223372036854775807n

export type ParseResult<T> = { ok: true; value: T } | { ok: false; reason: string }

/**
 * 一段十进制非负整数。只认数字：不接受符号、空格、小数点、科学计数法。
 * 前导零按数值处理（服务端也是），所以回规范化后的 BigInt。
 */
function parseDecimal(text: string, max: bigint): bigint | 'format' | 'range' {
  if (!/^[0-9]+$/.test(text)) return 'format'
  const value = BigInt(text)
  return value > max ? 'range' : value
}

/** `<ms>-<seq>` 或（`allowBare` 时）`<ms>`，规范化成去掉前导零的形式。 */
function parseIdParts(text: string, allowBare: boolean): ParseResult<string> {
  const parts = text.split('-')
  const formatError = allowBare ? t.stream.validate.idFormatOrMs : t.stream.validate.idFormat
  if (parts.length > 2 || (!allowBare && parts.length !== 2)) {
    return { ok: false, reason: formatError }
  }
  const values: bigint[] = []
  for (const part of parts) {
    const parsed = parseDecimal(part, STREAM_ID_PART_MAX)
    if (parsed === 'format') return { ok: false, reason: formatError }
    if (parsed === 'range') return { ok: false, reason: t.stream.validate.idPartTooLarge(String(STREAM_ID_PART_MAX)) }
    values.push(parsed)
  }
  return { ok: true, value: values.map(String).join('-') }
}

/**
 * XADD 的 ID：`*`（服务端生成）或完整的 `<ms>-<seq>`。首尾空白忽略。
 *
 * `0-0` 服务端必拒，这里直接拦。是否大于 `last-generated-id` 前端判断不了
 * （被删掉的条目也算），交给后端报翻译过的错误。
 */
export function parseXaddId(input: string): ParseResult<string> {
  const text = input.trim()
  if (text === '') return { ok: false, reason: t.stream.validate.xaddIdEmpty }
  if (text === '*') return { ok: true, value: '*' }
  const parsed = parseIdParts(text, false)
  if (parsed.ok && parsed.value === '0-0') return { ok: false, reason: t.stream.validate.idZero }
  return parsed
}

/** 完整的 `<ms>-<seq>`（`0-0` 也收）。首尾空白忽略。消费组的建组起点与读取位置用它。 */
export function parseStreamId(input: string): ParseResult<string> {
  const text = input.trim()
  if (text === '') return { ok: false, reason: t.stream.validate.idEmpty }
  return parseIdParts(text, false)
}

/** 比较两个完整 ID：两段都是 u64，超过 JS 安全整数，按 BigInt 逐段比。 */
export function compareStreamIds(a: string, b: string): -1 | 0 | 1 {
  const [aMs, aSeq] = a.split('-').map(BigInt)
  const [bMs, bSeq] = b.split('-').map(BigInt)
  if (aMs !== bMs) return aMs < bMs ? -1 : 1
  if (aSeq !== bSeq) return aSeq < bSeq ? -1 : 1
  return 0
}

/** XTRIM MINID 的阈值：`<ms>` 或 `<ms>-<seq>`。首尾空白忽略。 */
export function parseMinId(input: string): ParseResult<string> {
  const text = input.trim()
  if (text === '') return { ok: false, reason: t.stream.validate.idEmpty }
  return parseIdParts(text, true)
}

/** XTRIM MAXLEN 的 N：非负整数，规范化成十进制串。 */
export function parseMaxLen(input: string): ParseResult<bigint> {
  const text = input.trim()
  if (text === '') return { ok: false, reason: t.stream.validate.maxLenEmpty }
  const parsed = parseDecimal(text, MAXLEN_MAX)
  if (parsed === 'format') return { ok: false, reason: t.stream.validate.maxLenFormat }
  if (parsed === 'range') return { ok: false, reason: t.stream.validate.maxLenTooLarge(String(MAXLEN_MAX)) }
  return { ok: true, value: parsed }
}

export interface TrimEstimate {
  /** 将删除的条数；`upperBound` 时是上限 */
  count: number
  /** 近似裁剪（`~`）只按整个内部节点删，实际可能更少 */
  upperBound: boolean
}

/**
 * MAXLEN 试算：`max(0, length − n)`。近似模式下这是上限；
 * 不用删时两种模式都确定是 0。
 */
export function estimateMaxLenTrim(length: number, n: bigint, approximate: boolean): TrimEstimate {
  const count = n >= BigInt(length) ? 0 : length - Number(n)
  return { count, upperBound: approximate && count > 0 }
}

export type InsertPosition = 'head' | 'tail' | 'none'

/**
 * XADD 成功后新条目在已加载列表里的位置。新条目一定是最新的一条
 * （显式 ID 也必须大于 `last-generated-id`），所以不用比较 ID：
 * 最新在前 → 表头；最早在前且已加载完 → 表尾；否则它落在未加载的部分，只更新计数。
 */
export function streamInsertPosition(reversed: boolean, complete: boolean): InsertPosition {
  if (reversed) return 'head'
  return complete ? 'tail' : 'none'
}

/**
 * 把 XADD 后取回的新条目放进已加载列表，回新数组；不用动时回 `null`：
 * `none`，或者它已经在表里（取回途中别的读取先一步把它带了回来），不能插第二次。
 */
export function insertStreamEntry<T extends { id: string }>(
  rows: readonly T[],
  entry: T,
  position: InsertPosition,
): T[] | null {
  if (position === 'none' || rows.some(row => row.id === entry.id)) return null
  return position === 'head' ? [entry, ...rows] : [...rows, entry]
}

/** 行编辑的内容转成 XADD 的字段对。字段允许重名，至少一行。 */
export function streamFieldInputs(rows: InitialRow[]): StreamFieldInput[] {
  if (rows.length === 0 || rows.length > MAX_INITIAL_ROWS) {
    throw new Error(t.stream.validate.fieldCount(MAX_INITIAL_ROWS))
  }
  return rows.map(row => ({ fieldBase64: encodeDraft(row.field), valueBase64: encodeDraft(row.value) }))
}

/* ── 带引用策略的删除（XDELEX / XACKDEL / XTRIM 的策略） ── */

export interface RefPolicyOption {
  value: StreamRefPolicy
  label: string
  /** 选项下面的一句后果：对消费组待确认列表里的引用做了什么 */
  effect: string
}

const ENTRY_POLICY_ORDER: readonly StreamRefPolicy[] = ['keepRef', 'delRef', 'acked']

/**
 * 条目页「删除勾选」与「裁剪…」的三种策略（XDELEX、XTRIM）。默认 `keepRef`：与能力不可用时的
 * XDEL / 不带策略的 XTRIM 行为一致，有没有这项能力，默认删出来的结果都一样。
 * 是函数而不是常量：选项文案按当前语言取，在渲染时调用（`computed` 或模板里）。
 */
export function entryRefPolicies(): RefPolicyOption[] {
  return ENTRY_POLICY_ORDER.map((value) => {
    const text = t.stream.refPolicy[value]
    return { value, label: text.label, effect: text.effect }
  })
}

export interface OutcomeCounts {
  deleted: number
  /** `acked` 下还有组没读到或没确认，条目留着 */
  referenced: number
  /** XDELEX：流里已经没有；XACKDEL：这个组的待确认列表里没有 */
  missing: number
}

export function countOutcomes(outcomes: readonly StreamDeleteOutcome[]): OutcomeCounts {
  const counts: OutcomeCounts = { deleted: 0, referenced: 0, missing: 0 }
  for (const outcome of outcomes) counts[outcome] += 1
  return counts
}

/**
 * 结局是 `wanted` 之一的 ID，顺序同 `ids`。后端逐 ID 按请求的顺序回结局；万一格数对不上，
 * 缺的那几格不算任何结局 —— 不移除一行比移除一行还在服务端上的行安全。
 */
export function idsWithOutcome(
  ids: readonly string[],
  outcomes: readonly StreamDeleteOutcome[],
  wanted: readonly StreamDeleteOutcome[],
): string[] {
  return ids.filter((_, index) => {
    const outcome = outcomes[index]
    return outcome !== undefined && wanted.includes(outcome)
  })
}

export interface OutcomeNote {
  level: 'ok' | 'warn'
  title: string
  detail?: string
}

/**
 * 有条目已经不在（别处刚动过），或一条都没删时用 `warn`；只是按 `acked` 留下了还有引用的，
 * 那是用户选的结果，照常 `ok` 并在正文里说出条数。
 */
export function outcomeLevel(counts: OutcomeCounts): OutcomeNote['level'] {
  return counts.missing > 0 || counts.deleted === 0 ? 'warn' : 'ok'
}

/** 条目页按策略删除（XDELEX）之后的通知：删了几条、几条因为还有引用没删、几条已不存在。 */
export function entryDeleteNote(counts: OutcomeCounts): OutcomeNote {
  return {
    level: outcomeLevel(counts),
    title: t.stream.deleted(counts.deleted),
    detail:
      counts.referenced || counts.missing
        ? t.stream.delete.outcomeDetail(counts.referenced, counts.missing)
        : undefined,
  }
}

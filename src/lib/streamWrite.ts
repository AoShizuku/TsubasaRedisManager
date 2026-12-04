import { encodeDraft, MAX_INITIAL_ROWS, type InitialRow } from './keyCreation'
import type { StreamFieldInput } from '@/types/ipc'

/**
 * Stream 写路径（XADD / XTRIM）的纯函数：ID 格式校验、MAXLEN 试算、XADD 后的插入位置。
 * 见 doc/frontend/stream-viewer.md「追加消息」「裁剪」。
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
  const shape = allowBare ? '<毫秒> 或 <毫秒>-<序号>' : '<毫秒>-<序号>'
  if (parts.length > 2 || (!allowBare && parts.length !== 2)) {
    return { ok: false, reason: `ID 格式应为 ${shape}，两段都是非负整数` }
  }
  const values: bigint[] = []
  for (const part of parts) {
    const parsed = parseDecimal(part, STREAM_ID_PART_MAX)
    if (parsed === 'format') return { ok: false, reason: `ID 格式应为 ${shape}，两段都是非负整数` }
    if (parsed === 'range') return { ok: false, reason: `ID 的每一段不能超过 ${STREAM_ID_PART_MAX}` }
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
  if (text === '') return { ok: false, reason: '请输入 ID；填 * 由服务端生成' }
  if (text === '*') return { ok: true, value: '*' }
  const parsed = parseIdParts(text, false)
  if (parsed.ok && parsed.value === '0-0') return { ok: false, reason: 'ID 必须大于 0-0' }
  return parsed
}

/** 完整的 `<ms>-<seq>`（`0-0` 也收）。首尾空白忽略。消费组的建组起点与读取位置用它。 */
export function parseStreamId(input: string): ParseResult<string> {
  const text = input.trim()
  if (text === '') return { ok: false, reason: '请输入 ID' }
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
  if (text === '') return { ok: false, reason: '请输入 ID' }
  return parseIdParts(text, true)
}

/** XTRIM MAXLEN 的 N：非负整数，规范化成十进制串。 */
export function parseMaxLen(input: string): ParseResult<bigint> {
  const text = input.trim()
  if (text === '') return { ok: false, reason: '请输入要保留的条数' }
  const parsed = parseDecimal(text, MAXLEN_MAX)
  if (parsed === 'format') return { ok: false, reason: '保留条数必须是非负整数' }
  if (parsed === 'range') return { ok: false, reason: `保留条数不能超过 ${MAXLEN_MAX}` }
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
    throw new Error(`消息需要 1 至 ${MAX_INITIAL_ROWS} 个字段`)
  }
  return rows.map(row => ({ fieldBase64: encodeDraft(row.field), valueBase64: encodeDraft(row.value) }))
}

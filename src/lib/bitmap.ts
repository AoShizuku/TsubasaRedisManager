/**
 * 位图模式的纯函数：offset 换算、窗口内查找、扩展判定。
 *
 * 约定见 doc/frontend/bitmap-mode.md：从左到右 offset 递增，**每个字节最左一格是最高位**
 * （下标 0，掩码 `0x80`），与 hex 的书写顺序一致 —— `SETBIT k 0 1` 之后 hex 是 `80`。
 *
 * offset 最大到 2³² − 1，超出 JS 位运算的 32 位有符号范围：一律用除法与取余，
 * 不用 `>>` / `&`（`2 ** 31 >> 3` 是负数）。
 */

/** 一个窗口的字节数：一次 `GETRANGE` 读这么多，窗口之间翻页，窗口内按行虚拟化。 */
export const WINDOW_BYTES = 4096

/** `SETBIT` 的 offset 上限 2³² − 1。后端同样校验。 */
export const SETBIT_MAX_OFFSET = 2 ** 32 - 1

/** 补零扩展超过这个量走危险确认：`SETBIT` 一次分配、执行期间阻塞服务端。 */
export const EXTEND_CONFIRM_BYTES = 1024 * 1024

/** 不超过它的值用一条 `BITCOUNT`（`bitcount`），更大的走任务（`startBitcount`）。 */
export const SINGLE_BITCOUNT_BYTES = 1024 * 1024

/** 不超过它的值默认每行 4 B（格子带 0 / 1 数字），否则 8 B（只画色块）。 */
export const SMALL_VALUE_BYTES = 64

export type BytesPerRow = 4 | 8

/**
 * 两档行高（px）。**与 `tokens.css` 的 `--bm-row-4` / `--bm-row-8` 各登记一份**，
 * 改一处要改两处：虚拟化按这里算位置，CSS 按那里画行。
 */
export const BITMAP_ROW_HEIGHT: Record<BytesPerRow, number> = { 4: 26, 8: 18 }

export type Bit = 0 | 1

export interface BitLocation {
  /** 所在字节在整个值里的下标 */
  byte: number
  /** 字节内下标，0 是最高位 */
  index: number
  /** 这一位在字节里的掩码，下标 0 → 0x80 */
  mask: number
}

export function locate(offset: number): BitLocation {
  const index = offset % 8
  return { byte: Math.floor(offset / 8), index, mask: 0x80 >> index }
}

/** 字节里第 `index` 位（0 是最高位）。 */
export function bitOfByte(byte: number, index: number): Bit {
  return ((byte >> (7 - index)) & 1) as Bit
}

/** 窗口里某个 offset 的值。`windowStart` 是窗口首字节在整个值里的下标；不在窗口内为 null。 */
export function bitInWindow(bytes: Uint8Array, windowStart: number, offset: number): Bit | null {
  const { byte, index } = locate(offset)
  const local = byte - windowStart
  if (local < 0 || local >= bytes.length) return null
  return bitOfByte(bytes[local], index)
}

/** 把窗口里一位改成 `value`，返回新数组（`shallowRef` 靠换引用触发更新）。 */
export function withBit(bytes: Uint8Array, windowStart: number, offset: number, value: Bit): Uint8Array {
  const { byte, mask } = locate(offset)
  const local = byte - windowStart
  if (local < 0 || local >= bytes.length) return bytes
  const next = bytes.slice()
  next[local] = value ? next[local] | mask : next[local] & ~mask & 0xff
  return next
}

const POPCOUNT = Uint8Array.from({ length: 256 }, (_, value) => {
  let count = 0
  for (let rest = value; rest; rest &= rest - 1) count += 1
  return count
})

/** 窗口内 1 的个数：对已读字节查表，不发命令。 */
export function popcount(bytes: Uint8Array): number {
  let count = 0
  for (const byte of bytes) count += POPCOUNT[byte]
  return count
}

/**
 * 窗口内从 `fromOffset`（含）起的下一个 `bit`，没有为 null。
 * 整字节跳过：找 1 跳 `0x00`、找 0 跳 `0xff`，4 KiB 的窗口最坏也只是几千次比较。
 */
export function findInWindow(
  bytes: Uint8Array,
  windowStart: number,
  fromOffset: number,
  bit: Bit,
): number | null {
  const skip = bit ? 0x00 : 0xff
  const first = Math.max(fromOffset, windowStart * 8)
  for (let local = Math.floor(first / 8) - windowStart; local < bytes.length; local += 1) {
    const byte = bytes[local]
    if (byte === skip) continue
    const base = (windowStart + local) * 8
    for (let index = 0; index < 8; index += 1) {
      const offset = base + index
      if (offset >= first && bitOfByte(byte, index) === bit) return offset
    }
  }
  return null
}

export function windowCount(strlen: number): number {
  return Math.max(1, Math.ceil(strlen / WINDOW_BYTES))
}

export function windowOfOffset(offset: number): number {
  return Math.floor(Math.floor(offset / 8) / WINDOW_BYTES)
}

export function defaultBytesPerRow(strlen: number): BytesPerRow {
  return strlen <= SMALL_VALUE_BYTES ? 4 : 8
}

/** 不超过它的值只有一个窗口，窗口计数就是全量，不需要「全量计数」。 */
export function isSingleWindow(strlen: number): boolean {
  return strlen <= WINDOW_BYTES
}

export type OffsetInput = { ok: true; offset: number } | { ok: false; reason: string }

/** 跳转框的输入：允许 `1,000` / `1_000` / 空格分组，必须是不超过 `SETBIT` 上限的非负整数。 */
export function parseOffset(raw: string): OffsetInput {
  const digits = raw.replace(/[,_\s]/g, '')
  if (!/^\d+$/.test(digits)) return { ok: false, reason: '请输入非负整数 offset' }
  const offset = Number(digits)
  if (!Number.isSafeInteger(offset) || offset > SETBIT_MAX_OFFSET) {
    return {
      ok: false,
      reason: `超出 SETBIT 的上限：offset 最大 ${SETBIT_MAX_OFFSET.toLocaleString('en-US')}`,
    }
  }
  return { ok: true, offset }
}

export interface Extension {
  offset: number
  /** 扩展后的字节数：`offset / 8 + 1` */
  newLength: number
  /** 补了多少个零字节 */
  growth: number
  /** 补零超过 `EXTEND_CONFIRM_BYTES`，要走危险确认 */
  needsConfirm: boolean
}

/** offset 落在值之外时，写入它会把值补零扩展到多大；在值之内为 null。 */
export function extensionOf(offset: number, strlen: number): Extension | null {
  if (offset < strlen * 8) return null
  const newLength = Math.floor(offset / 8) + 1
  const growth = newLength - strlen
  return { offset, newLength, growth, needsConfirm: growth > EXTEND_CONFIRM_BYTES }
}

export function hexByte(byte: number): string {
  return byte.toString(16).padStart(2, '0')
}

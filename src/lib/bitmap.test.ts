import { describe, expect, it } from 'vitest'
import {
  EXTEND_CONFIRM_BYTES,
  SETBIT_MAX_OFFSET,
  WINDOW_BYTES,
  bitInWindow,
  defaultBytesPerRow,
  extensionOf,
  findInWindow,
  isSingleWindow,
  locate,
  parseOffset,
  popcount,
  windowCount,
  windowOfOffset,
  withBit,
} from './bitmap'

describe('locate', () => {
  it('字节内下标 0 是最高位：offset 0 的掩码是 0x80', () => {
    expect(locate(0)).toEqual({ byte: 0, index: 0, mask: 0x80 })
    expect(locate(7)).toEqual({ byte: 0, index: 7, mask: 0x01 })
    expect(locate(12)).toEqual({ byte: 1, index: 4, mask: 0x08 })
  })

  it('offset 超过 2³¹ 也不会被 32 位位运算折成负数', () => {
    expect(locate(SETBIT_MAX_OFFSET)).toEqual({ byte: 536_870_911, index: 7, mask: 0x01 })
    expect(locate(2 ** 31)).toEqual({ byte: 2 ** 28, index: 0, mask: 0x80 })
    expect(windowOfOffset(SETBIT_MAX_OFFSET)).toBe(Math.floor(536_870_911 / WINDOW_BYTES))
  })
})

describe('bitInWindow / withBit', () => {
  const bytes = Uint8Array.from([0x80, 0x40])

  it('SETBIT k 0 1 之后 hex 是 80：读回 offset 0 为 1', () => {
    expect(bitInWindow(bytes, 0, 0)).toBe(1)
    expect(bitInWindow(bytes, 0, 7)).toBe(0)
    expect(bitInWindow(bytes, 0, 9)).toBe(1)
  })

  it('窗口之外为 null', () => {
    expect(bitInWindow(bytes, 4096, 0)).toBeNull()
    expect(bitInWindow(bytes, 0, 16)).toBeNull()
  })

  it('改一位返回新数组，原数组不动', () => {
    const next = withBit(bytes, 0, 15, 1)
    expect(Array.from(next)).toEqual([0x80, 0x41])
    expect(Array.from(bytes)).toEqual([0x80, 0x40])
    expect(Array.from(withBit(next, 0, 0, 0))).toEqual([0x00, 0x41])
  })

  it('窗口偏移按整个值的 offset 算', () => {
    const window = Uint8Array.from([0x00, 0x00])
    expect(Array.from(withBit(window, 4096, 4096 * 8 + 9, 1))).toEqual([0x00, 0x40])
  })
})

describe('popcount', () => {
  it('窗口内 1 的个数', () => {
    expect(popcount(Uint8Array.from([0xff, 0x01, 0x00, 0x81]))).toBe(11)
    expect(popcount(new Uint8Array(0))).toBe(0)
  })
})

describe('findInWindow', () => {
  it('从选中位之后（含起点）找下一个 1', () => {
    const bytes = Uint8Array.from([0x00, 0x00, 0x10])
    expect(findInWindow(bytes, 0, 0, 1)).toBe(19)
    expect(findInWindow(bytes, 0, 20, 1)).toBeNull()
  })

  it('找 0 跳过全 1 字节', () => {
    const bytes = Uint8Array.from([0xff, 0xff, 0xfe])
    expect(findInWindow(bytes, 0, 0, 0)).toBe(23)
    expect(findInWindow(Uint8Array.from([0xff]), 0, 0, 0)).toBeNull()
  })

  it('起点在字节中间：同一字节里起点之前的位不算', () => {
    const bytes = Uint8Array.from([0b1010_0000])
    expect(findInWindow(bytes, 0, 1, 1)).toBe(2)
  })

  it('窗口不从 0 开始时返回的是整个值的 offset', () => {
    const bytes = Uint8Array.from([0x00, 0x01])
    expect(findInWindow(bytes, 4096, 0, 1)).toBe((4096 + 1) * 8 + 7)
  })
})

describe('extensionOf', () => {
  it('值之内不扩展', () => {
    expect(extensionOf(31, 4)).toBeNull()
  })

  it('值之外：扩展到 offset / 8 + 1', () => {
    expect(extensionOf(32, 4)).toEqual({ offset: 32, newLength: 5, growth: 1, needsConfirm: false })
    expect(extensionOf(119, 1)).toMatchObject({ newLength: 15, growth: 14 })
  })

  it('补零超过 1 MiB 才要危险确认，恰好 1 MiB 不要', () => {
    const exact = (EXTEND_CONFIRM_BYTES - 1) * 8
    expect(extensionOf(exact, 0)?.needsConfirm).toBe(false)
    expect(extensionOf(exact + 8, 0)?.needsConfirm).toBe(true)
    expect(extensionOf(SETBIT_MAX_OFFSET, 0)).toMatchObject({ newLength: 512 * 1024 * 1024, needsConfirm: true })
  })
})

describe('parseOffset', () => {
  it('允许分组符号', () => {
    expect(parseOffset('10,086')).toEqual({ ok: true, offset: 10086 })
    expect(parseOffset(' 1_000 000 ')).toEqual({ ok: true, offset: 1_000_000 })
  })

  it('非整数与负数被拒', () => {
    expect(parseOffset('-1').ok).toBe(false)
    expect(parseOffset('1.5').ok).toBe(false)
    expect(parseOffset('').ok).toBe(false)
  })

  it('超过 2³² − 1 被拒，等于上限可以', () => {
    expect(parseOffset(String(SETBIT_MAX_OFFSET))).toEqual({ ok: true, offset: SETBIT_MAX_OFFSET })
    expect(parseOffset(String(SETBIT_MAX_OFFSET + 1)).ok).toBe(false)
  })
})

describe('窗口与每行宽度', () => {
  it('不超过 64 B 默认每行 4 B，否则 8 B', () => {
    expect(defaultBytesPerRow(0)).toBe(4)
    expect(defaultBytesPerRow(64)).toBe(4)
    expect(defaultBytesPerRow(65)).toBe(8)
  })

  it('窗口数至少为 1，单窗口时不需要全量计数', () => {
    expect(windowCount(0)).toBe(1)
    expect(windowCount(WINDOW_BYTES)).toBe(1)
    expect(windowCount(WINDOW_BYTES + 1)).toBe(2)
    expect(isSingleWindow(WINDOW_BYTES)).toBe(true)
    expect(isSingleWindow(WINDOW_BYTES + 1)).toBe(false)
  })
})

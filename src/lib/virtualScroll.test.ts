import { describe, expect, it } from 'vitest'
import {
  anchorFromScroll,
  clampAnchor,
  MAX_SCROLL_HEIGHT,
  revealAnchor,
  rowWindow,
  scrollTopForAnchor,
  type ScrollGeometry,
} from './virtualScroll'

/** 用户滚到 scrollTop：先算锚点，再按锚点出窗口（JsonTree 的 onScroll 就是这样） */
function scrolledTo(geometry: ScrollGeometry, scrollTop: number, overscan = 0) {
  const anchor = anchorFromScroll({ ...geometry, scrollTop })
  return { anchor, win: rowWindow({ ...geometry, anchor, scrollTop, overscan }) }
}

/** 行数等变了：锚点不动，scrollTop 按新的几何反推（JsonTree 的 applyAnchor） */
function relaid(geometry: ScrollGeometry, anchor: number, overscan = 0) {
  const kept = clampAnchor({ ...geometry, anchor })
  const scrollTop = scrollTopForAnchor({ ...geometry, anchor: kept })
  return { anchor: kept, scrollTop, win: rowWindow({ ...geometry, anchor: kept, scrollTop, overscan }) }
}

describe('rowWindow', () => {
  it('不压缩：锚点就是 scrollTop / 行高，overscan 夹在两端', () => {
    const { anchor, win } = scrolledTo({ count: 1000, rowHeight: 30, viewport: 90 }, 300, 2)
    expect(anchor).toBe(10)
    expect(win).toEqual({ first: 8, last: 14, visibleFirst: 10, visibleLast: 12, height: 30_000, shift: 0 })
  })

  it('半行露出也算可见', () => {
    const { win } = scrolledTo({ count: 1000, rowHeight: 30, viewport: 60 }, 15)
    expect([win.visibleFirst, win.visibleLast]).toEqual([0, 2])
  })

  it('没有行、视口还没量出来', () => {
    expect(rowWindow({ count: 0, rowHeight: 30, viewport: 300, anchor: 0, scrollTop: 0, overscan: 5 })).toMatchObject({
      first: 0,
      last: -1,
      height: 0,
    })
    const unmeasured = rowWindow({ count: 10, rowHeight: 30, viewport: 0, anchor: 0, scrollTop: 0, overscan: 3 })
    expect([unmeasured.visibleFirst, unmeasured.visibleLast, unmeasured.last]).toEqual([0, 0, 3])
  })

  it('锚点超出行数时夹到最后一屏', () => {
    const win = rowWindow({ count: 5, rowHeight: 30, viewport: 90, anchor: 300, scrollTop: 60, overscan: 1 })
    expect([win.visibleFirst, win.visibleLast, win.last]).toEqual([2, 4, 4])
  })

  it('行相对视口的位置只看锚点：scrollTop 被取整或还没设回去时，看到的是同一屏', () => {
    const geometry = { count: 2_000_000, rowHeight: 30, viewport: 600 }
    const anchor = 1_234_567.25
    for (const scrollTop of [5_000_000, 5_000_000.4, 4_999_999]) {
      const win = rowWindow({ ...geometry, anchor, scrollTop, overscan: 0 })
      const top = win.visibleFirst * 30 - win.shift
      expect(top - scrollTop).toBeCloseTo(-0.25 * 30, 6)
    }
  })

  it('超过高度上限时按比例压缩：拖到底是最后一行，行落在撑高元素里', () => {
    const geometry = { count: 2_000_000, rowHeight: 30, viewport: 600 }
    const top = scrolledTo(geometry, 0)
    expect(top.win.height).toBe(MAX_SCROLL_HEIGHT)
    expect(top.win.visibleFirst).toBe(0)

    const bottomScroll = MAX_SCROLL_HEIGHT - 600
    const bottom = scrolledTo(geometry, bottomScroll)
    expect(bottom.win.visibleLast).toBe(geometry.count - 1)
    const lastTop = bottom.win.visibleLast * 30 - bottom.win.shift
    expect(lastTop + 30).toBeCloseTo(bottomScroll + 600, 3)

    const middle = scrolledTo(geometry, 5_000_000)
    const firstTop = middle.win.visibleFirst * 30 - middle.win.shift
    expect(firstTop).toBeLessThanOrEqual(5_000_000)
    expect(firstTop + 30).toBeGreaterThan(5_000_000)
  })
})

describe('压缩时行数变化不漂移', () => {
  const base = { rowHeight: 30, viewport: 600 }

  it('100 万行滚到中间，视口里展开 1000 行：第一行不变（只存 scrollTop 时会漂到 +500）', () => {
    const before = scrolledTo({ ...base, count: 1_000_000 }, 8_000_000)
    expect(before.win.visibleFirst).toBeGreaterThan(400_000)

    for (const delta of [1, 1000, 250_000, -1000, -400_000]) {
      const after = relaid({ ...base, count: 1_000_000 + delta }, before.anchor)
      expect(after.win.visibleFirst).toBe(before.win.visibleFirst)
      // 而且行在视口里的位置也没动
      const offsetBefore = before.win.visibleFirst * 30 - before.win.shift - 8_000_000
      const offsetAfter = after.win.visibleFirst * 30 - after.win.shift - after.scrollTop
      expect(offsetAfter).toBeCloseTo(offsetBefore, 6)
    }
  })

  it('从压缩变成不压缩、或反过来，锚点都留在原地', () => {
    const start = relaid({ ...base, count: 400_000 }, 123_456)
    expect(start.win.visibleFirst).toBe(123_456)
    expect(relaid({ ...base, count: 200_000 }, start.anchor).win.visibleFirst).toBe(123_456)
    expect(relaid({ ...base, count: 5_000_000 }, start.anchor).win.visibleFirst).toBe(123_456)
  })

  it('行数少到锚点放不下：夹到最后一屏', () => {
    const after = relaid({ ...base, count: 100 }, 900_000)
    expect(after.win.visibleLast).toBe(99)
    expect(after.anchor).toBe(80)
  })

  it('视口与行高变了，锚点那一行仍在顶边', () => {
    const before = scrolledTo({ ...base, count: 1_000_000 }, 6_000_000)
    expect(relaid({ count: 1_000_000, rowHeight: 30, viewport: 900 }, before.anchor).win.visibleFirst).toBe(
      before.win.visibleFirst,
    )
    expect(relaid({ count: 1_000_000, rowHeight: 34, viewport: 600 }, before.anchor).win.visibleFirst).toBe(
      before.win.visibleFirst,
    )
  })

  it('scrollTop 与锚点往返：误差不超过一个压缩比', () => {
    const geometry = { ...base, count: 3_000_000 }
    for (const anchor of [0, 17.5, 1_000_000, 2_999_980]) {
      const scrollTop = scrollTopForAnchor({ ...geometry, anchor })
      const back = anchorFromScroll({ ...geometry, scrollTop: Math.round(scrollTop) })
      expect(Math.abs(back - anchor)).toBeLessThan(1)
    }
  })
})

describe('revealAnchor', () => {
  const base = { count: 1000, rowHeight: 30, viewport: 90 }

  it('已经完整可见：不动', () => {
    expect(revealAnchor({ ...base, index: 11, anchor: 10 })).toBeNull()
  })

  it('在上方顶对齐，在下方底对齐', () => {
    expect(revealAnchor({ ...base, index: 5, anchor: 10 })).toBe(5)
    expect(revealAnchor({ ...base, index: 20, anchor: 10 })).toBe(18)
    // 半露的行也要整行露出来
    expect(revealAnchor({ ...base, index: 13, anchor: 10.5 })).toBe(11)
  })

  it('越界的行号不滚', () => {
    expect(revealAnchor({ ...base, index: -1, anchor: 0 })).toBeNull()
    expect(revealAnchor({ ...base, index: 1000, anchor: 0 })).toBeNull()
  })

  it('压缩时设到锚点后这一行完整可见', () => {
    const geometry = { count: 2_000_000, rowHeight: 30, viewport: 600 }
    for (const index of [0, 777_777, 1_234_567, 1_999_999]) {
      const anchor = revealAnchor({ ...geometry, index, anchor: 0 }) ?? 0
      const scrollTop = scrollTopForAnchor({ ...geometry, anchor })
      const win = rowWindow({ ...geometry, anchor, scrollTop, overscan: 0 })
      const top = index * 30 - win.shift
      expect(top).toBeGreaterThanOrEqual(scrollTop - 1e-6)
      expect(top + 30).toBeLessThanOrEqual(scrollTop + 600 + 1e-6)
    }
  })
})

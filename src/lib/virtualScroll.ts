/**
 * 定高行的虚拟滚动：只按行号算位置，不为任何一行建对象。
 *
 * JSON 树用它而不是 `@tanstack/vue-virtual`，理由见 doc/frontend/json-viewer.md「虚拟化」：
 * 行是按行号现算的，一个展开的 100 万项数组不该先摊成 100 万份测量记录；
 * 而且行数可以多到撑高元素超出浏览器的高度上限，要按比例压缩滚动区。
 *
 * **滚动位置以锚点为准，不以 scrollTop 为准。** 锚点是视口顶边落在第几行（可带小数）。
 * 压缩时 scrollTop 与行号的比例随总行数变：只存 scrollTop 的话，视口中间展开一个节点、名单到达、
 * 数组变长变短，视口都会按「滚动比例 × 增减的行数」漂走。行数、视口、行高变了以后，
 * 由锚点反推 scrollTop（`scrollTopForAnchor`），与不压缩时浏览器保持 scrollTop 不动是同一个效果。
 */

/**
 * 撑高元素的最大高度。Chromium 的布局坐标上限约 3355 万 px，超过的部分直接被截掉、滚不到；
 * 100 万行 × 宽松密度 34px 就已经超了。取一半留足余量，超过时按比例压缩。
 */
export const MAX_SCROLL_HEIGHT = 16_000_000

export interface ScrollGeometry {
  count: number
  rowHeight: number
  /** 视口高度（clientHeight） */
  viewport: number
  maxHeight?: number
}

export interface RowWindow {
  /** 要渲染的行号区间（含两端，已含 overscan）；没有行时 `last < first` */
  first: number
  last: number
  /** 视口里真正看得到的行（不含 overscan） */
  visibleFirst: number
  visibleLast: number
  /** 撑高元素的高度 */
  height: number
  /** 第 i 行的 top = `i * rowHeight - shift` */
  shift: number
}

interface Scale {
  natural: number
  height: number
  /** 虚拟位置 / 滚动位置；不压缩时为 1 */
  ratio: number
}

function scaleOf(geometry: ScrollGeometry): Scale {
  const { count, rowHeight, viewport } = geometry
  const natural = Math.max(0, count) * rowHeight
  const height = Math.min(natural, geometry.maxHeight ?? MAX_SCROLL_HEIGHT)
  const scrollable = height - viewport
  const ratio = natural > height && scrollable > 0 ? (natural - viewport) / scrollable : 1
  return { natural, height, ratio }
}

function clamp(value: number, low: number, high: number): number {
  return Math.min(high, Math.max(low, value))
}

/** 锚点能取的最大值：最后一行贴着视口底边。 */
export function clampAnchor(geometry: ScrollGeometry & { anchor: number }): number {
  if (geometry.rowHeight <= 0) return 0
  const { natural } = scaleOf(geometry)
  return clamp(geometry.anchor, 0, Math.max(0, natural - geometry.viewport) / geometry.rowHeight)
}

/** 用户滚动了：由 scrollTop 算锚点。压缩时滚动位置线性映射到虚拟位置，拖到底就是最后一行。 */
export function anchorFromScroll(geometry: ScrollGeometry & { scrollTop: number }): number {
  if (geometry.rowHeight <= 0) return 0
  const { ratio } = scaleOf(geometry)
  return clampAnchor({ ...geometry, anchor: (geometry.scrollTop * ratio) / geometry.rowHeight })
}

/** 行数、视口或行高变了：要让视口顶边仍落在锚点那一行，scrollTop 该设多少。 */
export function scrollTopForAnchor(geometry: ScrollGeometry & { anchor: number }): number {
  const { height, ratio } = scaleOf(geometry)
  const virtualTop = clampAnchor(geometry) * geometry.rowHeight
  return clamp(virtualTop / ratio, 0, Math.max(0, height - geometry.viewport))
}

/**
 * 按锚点算出要渲染的行。`scrollTop` 是容器此刻真实的 scrollTop，只用来把行摆进视口：
 * 行的位置相对视口始终是「行号 × 行高 − 锚点的虚拟位置」，scrollTop 被浏览器取整、
 * 或者还没按新的锚点设回去时，看到的都是同一屏。
 */
export function rowWindow(
  geometry: ScrollGeometry & { anchor: number; scrollTop: number; overscan: number },
): RowWindow {
  const { count, rowHeight, viewport, overscan } = geometry
  const { height } = scaleOf(geometry)
  if (count <= 0 || rowHeight <= 0) {
    return { first: 0, last: -1, visibleFirst: 0, visibleLast: -1, height: 0, shift: 0 }
  }
  const virtualTop = clampAnchor(geometry) * rowHeight
  const visibleFirst = Math.min(count - 1, Math.floor(virtualTop / rowHeight))
  const visibleLast = Math.min(
    count - 1,
    Math.max(visibleFirst, Math.ceil((virtualTop + viewport) / rowHeight) - 1),
  )
  return {
    first: Math.max(0, visibleFirst - overscan),
    last: Math.min(count - 1, visibleLast + overscan),
    visibleFirst,
    visibleLast,
    height,
    shift: virtualTop - geometry.scrollTop,
  }
}

/**
 * 让第 `index` 行完整出现在视口里要设的锚点；已经完整可见时返回 null。
 * 在上方就顶对齐，在下方就底对齐，与原生 `scrollIntoView({ block: 'nearest' })` 一致。
 */
export function revealAnchor(geometry: ScrollGeometry & { anchor: number; index: number }): number | null {
  const { index, count, rowHeight, viewport } = geometry
  if (index < 0 || index >= count || rowHeight <= 0) return null
  const top = clampAnchor(geometry)
  const rows = viewport / rowHeight
  if (index < top) return index
  if (index + 1 > top + rows) return clampAnchor({ ...geometry, anchor: index + 1 - rows })
  return null
}

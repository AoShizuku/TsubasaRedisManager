import { toSingleLine } from './format'
import { bytesLabel, keyId, textLabel } from './redisKey'
import { base64Of, bytesFromBase64, isBinaryText, textOf, textValue } from './redisText'
import type {
  JsonArrayWindow,
  JsonEntry,
  JsonObjectKeys,
  JsonSegment,
  JsonValue,
  RedisText,
} from '@/types/ipc'

/**
 * JSON 查看器的树：状态、按行号现算的行、按需取数的计划。纯逻辑，不碰 Vue 与 IPC。
 * 见 doc/frontend/json-viewer.md。
 *
 * - **定位符是名字，不是位置**：对象的子节点按字段名取明细，数组按下标；行号只是显示顺序。
 * - **不摊平**：一个展开的 100 万项数组不建 100 万个行对象。`buildLayout` 只为展开过的容器记一段区间，
 *   `rowAt` 按行号现算那一行；建一次布局的开销只和展开的容器数有关。
 * - **前端不拼 JSONPath**：路径是段数组（`JsonSegment[]`），名字是字节的 base64，拼接与显示文本都在后端。
 */

/* ── 常量 ───────────────────────────────────────────── */

/** 对象一窗最多按多少个名字取明细：后端 `redis_json_object_window` 的上限。 */
export const OBJECT_WINDOW_LIMIT = 500
/**
 * 数组按块取明细，块号对齐：去重只看块号，来回滚动不会把同一段切成大小不一的几次请求。
 * 不超过后端 `redis_json_array_window` 的 count 上限 500。
 */
export const ARRAY_BLOCK = 100
/** 字段名单不少于这么多时，对象下面出一行本地筛选。几十个字段滚一下就看完了，不值得占一行。 */
export const FILTER_MIN_FIELDS = 100
/** 字符串预览的字符数。一行放不下更多，完整值在抽屉里看。 */
export const STRING_PREVIEW_CHARS = 200
/**
 * 一个容器最多缓存多少格明细、估计占多少字节，超过就丢掉离刚取回的那一窗最远的（`trimCache`）。
 * 数组可以有上千万项、对象可以有 20 万个字段，每格字符串最多是成员值上限那么大：拖着滚动条走一遍
 * 不该把每一格都留在内存里，丢掉的滚回来时再取。按字节也按条数：只按条数管不住大值，只按字节管不住
 * 千万个小数字。
 */
export const CACHE_ENTRY_LIMIT = 20_000
export const CACHE_BYTE_LIMIT = 32 * 1024 * 1024
/** 修剪到上限的这个比例：留出余量，不至于每来一窗都修一次 */
const CACHE_TRIM_TO = 0.75

/* ── 身份与路径 ──────────────────────────────────────── */

/**
 * 字段名在父对象里的身份。与 key 名同一个单射（`keyId`）：文本名就是原文、零开销，二进制名带 base64。
 * 不用 base64 当身份：20 万个名字逐个编码要几百毫秒，而身份在建行时每行都要算。
 */
export type ChildId = string

export function nameId(name: RedisText): ChildId {
  return keyId(name)
}

/** 根节点的键。 */
export const ROOT_KEY = ''

/*
 * 节点的键：父节点的键 + 本层一段。名字段写成 `n<长度>:<身份>`，下标段写成 `i<下标>;`，
 * 是无前缀码 —— 所以「以 K 开头」当且仅当是 K 自己或它的后代，丢一棵子树只要按前缀删（`dropSubtree`）。
 */
export function nameChildKey(parentKey: string, id: ChildId): string {
  return `${parentKey}n${id.length}:${id}`
}

export function indexChildKey(parentKey: string, index: number): string {
  return `${parentKey}i${index};`
}

/** 路径的一步，显示用：对象的字段名（原始的 `RedisText`）或数组下标。 */
export type JsonStep = { name: RedisText } | { index: number }

/** 发给后端的段：名字是字节的 base64。 */
export function segmentOf(step: JsonStep): JsonSegment {
  return 'name' in step ? { name: base64Of(step.name) } : { index: step.index }
}

/**
 * 一个节点的引用。`path` 发给后端，`trail` 给面包屑与标题；两者一一对应。
 * 值不在这里：节点的值放在父容器里（根在 `state.root`），用 `entryOf` 现取。
 */
export interface JsonNodeRef {
  key: string
  /** 根为 null */
  parentKey: string | null
  /** 在父容器里的身份：对象是 `ChildId`，数组是下标；根为 null */
  childId: ChildId | number | null
  path: JsonSegment[]
  trail: JsonStep[]
}

export const ROOT_REF: JsonNodeRef = { key: ROOT_KEY, parentKey: null, childId: null, path: [], trail: [] }

/**
 * 「以文本编辑」的目标：打开哪个节点的文本，打开后把光标放到哪个字段的键上。
 * 无法按路径访问的字段走它的父节点（`focusName` 是这个字段的名字），见 doc/frontend/json-viewer.md「无法按路径访问的节点」。
 */
export interface JsonEditTarget {
  ref: JsonNodeRef
  focusName: RedisText | null
}

/** 由显示路径重建引用（面包屑、选中回退、下标挪动之后）。 */
export function refOfTrail(trail: readonly JsonStep[]): JsonNodeRef {
  return trail.reduce(childRef, ROOT_REF)
}

/** 一个容器节点自己的引用（容器状态里多出来的字段不带出去）。 */
export function refOfContainer(container: JsonNodeRef): JsonNodeRef {
  const { key, parentKey, childId, path, trail } = container
  return { key, parentKey, childId, path, trail }
}

export function childRef(parent: JsonNodeRef, step: JsonStep): JsonNodeRef {
  let key: string
  let childId: ChildId | number
  if ('name' in step) {
    childId = nameId(step.name)
    key = nameChildKey(parent.key, childId)
  } else {
    childId = step.index
    key = indexChildKey(parent.key, step.index)
  }
  return {
    key,
    parentKey: parent.key,
    childId,
    path: [...parent.path, segmentOf(step)],
    trail: [...parent.trail, step],
  }
}

/** 字段名的显示文本：与 key 名同一套转义（控制字符与非法字节写成 `\xNN`），见 doc/frontend/key-tree.md「二进制 key」。 */
export function jsonNameLabel(name: RedisText): string {
  return name.base64 !== null ? bytesLabel(bytesFromBase64(name.base64)) : textLabel(name.text ?? '')
}

/* ── 状态 ───────────────────────────────────────────── */

export type ObjectListing =
  | { status: 'loading' }
  /** `OBJKEYS` 的完整名单。名字是定位符，从不截断 */
  | { status: 'listed'; names: RedisText[] }
  /** 超过默认门槛没有列；`forcing` = 「仍然列出」的请求在途 */
  | { status: 'tooWide'; len: number; canForce: boolean; forcing: boolean }
  /** 名单字节数超过上限（`redis.json_keys_too_large`），只能按名称打开 */
  | { status: 'tooLarge'; message: string }
  | { status: 'error'; message: string }

interface ContainerCommon extends JsonNodeRef {
  /** 读窗口失败的原因。非空时不再自动重取，头部给「重试」—— 否则每次滚动都会再撞一次同一个错误 */
  windowError: string | null
  /** `entries` 估计占的字节数（`entryCost` 之和），随写入与淘汰增减 */
  cacheBytes: number
  /**
   * 最近一次本地改动结构（插入、删除、新增字段）时的请求序号。序号比它小的窗口请求是按改动之前的下标或名单排的，
   * 回来时整窗丢弃、重取 —— 否则旧下标上的值会落到挪过位的格子里。
   */
  structureSeq: number
}

/** 展开过的对象。折叠后状态留着，再展开不重取名单。 */
export interface ObjectContainer extends ContainerCommon {
  kind: 'object'
  listing: ObjectListing
  /** 没有名单时「按名称打开」挂上来的字段，按打开的顺序 */
  opened: RedisText[]
  /** 本地筛选的输入；`filtered` 是按它算出的名单，空输入为 null */
  filter: string
  filtered: RedisText[] | null
  entries: Map<ChildId, JsonEntry>
  /** 身份 → 显示位置，按需建（展开子节点、定位选中行时用到）；名单或筛选变了就作废 */
  positions: Map<ChildId, number> | null
  /** 名单是「仍然列出」取来的：写入之后重取名单也要带 `force` */
  forced: boolean
}

export interface ArrayContainer extends ContainerCommon {
  kind: 'array'
  /** 当前长度，以最新一次请求带回的为准（`lenSeq`） */
  len: number
  lenSeq: number
  entries: Map<number, JsonEntry>
  /**
   * 插入、删除之后要重新核对的下标：这些格子底下有展开过的子容器，明细先留着（布局靠它摆子树），
   * 但窗口照样重取；取回来的种类与子容器对不上就标成过时（`applyArrayWindow`）。
   */
  recheck: Set<number>
}

export type JsonContainer = ObjectContainer | ArrayContainer

export interface JsonTreeState {
  /** 根节点的值；undefined = 还没读到 */
  root: JsonEntry | undefined
  /** 展开过的容器，按节点键 */
  containers: Map<string, JsonContainer>
  /** 当前展开的节点键 */
  expanded: Set<string>
}

export function createTreeState(): JsonTreeState {
  return { root: undefined, containers: new Map(), expanded: new Set() }
}

type ContainerValue = Extract<JsonValue, { kind: 'object' | 'array' }>

export function isContainerValue(value: JsonValue): value is ContainerValue {
  return value.kind === 'object' || value.kind === 'array'
}

/** 能展开：读到了、是容器、而且不空。 */
export function isExpandable(entry: JsonEntry | undefined): boolean {
  return entry?.state === 'ok' && isContainerValue(entry.value) && entry.value.len > 0
}

export function entryOf(
  state: JsonTreeState,
  ref: Pick<JsonNodeRef, 'parentKey' | 'childId'>,
): JsonEntry | undefined {
  if (ref.parentKey === null) return state.root
  const parent = state.containers.get(ref.parentKey)
  if (!parent || ref.childId === null) return undefined
  if (parent.kind === 'array') return typeof ref.childId === 'number' ? parent.entries.get(ref.childId) : undefined
  return typeof ref.childId === 'string' ? parent.entries.get(ref.childId) : undefined
}

/** 丢掉一个节点及其后代的全部容器状态与展开标记（节点键是无前缀码，按前缀删即可）。 */
export function dropSubtree(state: JsonTreeState, key: string): void {
  for (const candidate of [...state.containers.keys()]) {
    if (candidate.startsWith(key)) state.containers.delete(candidate)
  }
  for (const candidate of [...state.expanded]) {
    if (candidate.startsWith(key)) state.expanded.delete(candidate)
  }
}

/**
 * 数组长度以最新的请求为准：两次请求并发时，后发先到的那次带回的是更新的长度，
 * 先发后到的不能把它改回去。变短时越界的明细与展开过的子树一并丢掉。
 */
export function setArrayLen(state: JsonTreeState, container: ArrayContainer, len: number, seq: number): void {
  if (seq <= container.lenSeq) return
  container.lenSeq = seq
  if (len >= container.len) {
    container.len = len
    return
  }
  container.len = len
  for (const [index, entry] of [...container.entries]) {
    if (index < len) continue
    container.entries.delete(index)
    container.cacheBytes -= entryCost(entry)
  }
  for (const index of [...container.recheck]) if (index >= len) container.recheck.delete(index)
  for (const candidate of [...state.containers.values()]) {
    if (candidate.parentKey === container.key && typeof candidate.childId === 'number' && candidate.childId >= len) {
      dropSubtree(state, candidate.key)
    }
  }
}

/**
 * 写入一个节点的值（父容器里的那一格；根写 `state.root`）。父容器已经不在了就什么都不做。
 *
 * 节点自己展开过的容器状态和新值对不上了（不再是 ok、不再是同一种容器）就连子树一起丢掉：
 * 留着会在新值下面挂一份旧结构。还是同一种数组时，长度顺便按请求序号更新。
 */
export function setEntry(
  state: JsonTreeState,
  parentKey: string | null,
  childId: ChildId | number | null,
  entry: JsonEntry,
  seq: number,
): void {
  let key: string
  if (parentKey === null) {
    state.root = entry
    key = ROOT_KEY
  } else {
    const parent = state.containers.get(parentKey)
    if (!parent) return
    let previous: JsonEntry | undefined
    if (parent.kind === 'array') {
      if (typeof childId !== 'number') return
      previous = parent.entries.get(childId)
      parent.entries.set(childId, entry)
      key = indexChildKey(parentKey, childId)
    } else {
      if (typeof childId !== 'string') return
      previous = parent.entries.get(childId)
      parent.entries.set(childId, entry)
      key = nameChildKey(parentKey, childId)
    }
    parent.cacheBytes += entryCost(entry) - (previous ? entryCost(previous) : 0)
  }
  const own = state.containers.get(key)
  if (!own) return
  if (entry.state !== 'ok' || entry.value.kind !== own.kind) {
    dropSubtree(state, key)
    return
  }
  if (own.kind === 'array' && entry.value.kind === 'array') setArrayLen(state, own, entry.value.len, seq)
  // 宽对象头部写的字段总数跟着最新的读数走（新增、删除字段之后会重读这个对象）
  if (own.kind === 'object' && entry.value.kind === 'object' && own.listing.status === 'tooWide') {
    own.listing = { ...own.listing, len: entry.value.len }
  }
}

/**
 * 展开一个容器节点：没有容器状态就按值建一份（对象的名单待取），已有的沿用 —— 折叠再展开不重取。
 * 上次取名单失败的回到待取。返回容器，调用方看 `listing.status === 'loading'` 决定要不要去取名单。
 */
export function openContainer(state: JsonTreeState, ref: JsonNodeRef, value: ContainerValue): JsonContainer {
  let container = state.containers.get(ref.key)
  if (container && container.kind !== value.kind) {
    dropSubtree(state, ref.key)
    container = undefined
  }
  if (!container) {
    const common = { ...ref, windowError: null, cacheBytes: 0, structureSeq: 0 }
    container =
      value.kind === 'object'
        ? {
            ...common,
            kind: 'object',
            listing: { status: 'loading' },
            opened: [],
            filter: '',
            filtered: null,
            entries: new Map(),
            positions: null,
            forced: false,
          }
        : { ...common, kind: 'array', len: value.len, lenSeq: 0, entries: new Map(), recheck: new Set() }
    state.containers.set(ref.key, container)
  } else if (container.kind === 'object' && container.listing.status === 'error') {
    container.listing = { status: 'loading' }
  }
  state.expanded.add(ref.key)
  return container
}

/** 对象当前显示的子节点：有名单时是（筛选后的）名单，没有名单时是按名称打开的字段。 */
export function objectChildren(container: ObjectContainer): readonly RedisText[] {
  switch (container.listing.status) {
    case 'listed':
      return container.filtered ?? container.listing.names
    case 'tooWide':
    case 'tooLarge':
      return container.opened
    default:
      return []
  }
}

export function childCount(container: JsonContainer): number {
  return container.kind === 'array' ? container.len : objectChildren(container).length
}

/** 子节点在父容器里的显示位置；不在（被筛掉、已越界）为 -1。 */
export function positionOf(container: JsonContainer, childId: ChildId | number | null): number {
  if (container.kind === 'array') {
    return typeof childId === 'number' && childId >= 0 && childId < container.len ? childId : -1
  }
  if (typeof childId !== 'string') return -1
  if (!container.positions) {
    const positions = new Map<ChildId, number>()
    objectChildren(container).forEach((name, index) => positions.set(nameId(name), index))
    container.positions = positions
  }
  return container.positions.get(childId) ?? -1
}

/** 本地筛选：按显示文本、不分大小写地包含。名字是定位符，筛的只是显示，不改名单本身。 */
export function filterNames(names: readonly RedisText[], query: string): RedisText[] {
  const needle = query.toLowerCase()
  if (!needle) return [...names]
  return names.filter((name) => jsonNameLabel(name).toLowerCase().includes(needle))
}

/** 按 `container.filter` 重算筛选结果。输入框边打边写 `filter`，这一步由调用方防抖后再做。 */
export function applyFilter(container: ObjectContainer): void {
  container.positions = null
  container.filtered =
    container.listing.status === 'listed' && container.filter
      ? filterNames(container.listing.names, container.filter)
      : null
}

export function applyObjectKeys(container: ObjectContainer, result: JsonObjectKeys): void {
  if (result.status === 'listed') {
    container.listing = { status: 'listed', names: result.names }
    // 按名称打开过的字段都在完整名单里了
    container.opened = []
  } else {
    container.listing = { status: 'tooWide', len: result.len, canForce: result.canForce, forcing: false }
  }
  applyFilter(container)
}

/**
 * 一窗对象明细，与请求的名字一一对齐。`keep`：修剪缓存时不能丢的那一格（当前节点或它的祖先在这个对象里的身份）。
 */
export function applyObjectWindow(
  state: JsonTreeState,
  container: ObjectContainer,
  names: readonly RedisText[],
  entries: readonly JsonEntry[],
  seq: number,
  keep: ChildId | number | null = null,
): void {
  names.forEach((name, index) => {
    const entry = entries[index]
    if (entry) setEntry(state, container.key, nameId(name), entry, seq)
  })
  if (!names.length) return
  // 一窗的名字按显示顺序排，首尾的位置定出这一窗在哪
  const first = positionOf(container, nameId(names[0]))
  const last = positionOf(container, nameId(names[names.length - 1]))
  trimCache(state, container, first >= 0 && last >= 0 ? (first + last) / 2 : Math.max(first, last, 0), keep)
}

/** 一窗数组明细。`keep` 同 `applyObjectWindow`。 */
export function applyArrayWindow(
  state: JsonTreeState,
  container: ArrayContainer,
  start: number,
  window: JsonArrayWindow,
  seq: number,
  keep: ChildId | number | null = null,
): void {
  setArrayLen(state, container, window.len, seq)
  window.entries.forEach((entry, offset) => {
    const index = start + offset
    // 更新的请求已经把数组改短了：这次带回的尾巴不算数
    if (index >= container.len) return
    if (container.recheck.delete(index)) {
      // 插入、删除之后按平移下标保留的子容器：取回来的已经不是同一种容器，说明这个下标上换了东西，标成过时
      const own = state.containers.get(indexChildKey(container.key, index))
      if (own && (entry.state !== 'ok' || entry.value.kind !== own.kind)) {
        setEntry(state, container.key, index, { state: 'stale' }, seq)
        return
      }
    }
    setEntry(state, container.key, index, entry, seq)
  })
  trimCache(state, container, start + window.entries.length / 2, keep)
}

/** 一格明细在内存里大约占多少字节：JS 字符串按 UTF-16 算，再加对象本身的开销。 */
export function entryCost(entry: JsonEntry): number {
  const overhead = 64
  if (entry.state !== 'ok') return overhead
  const value = entry.value
  if (value.kind === 'string' && value.value) {
    return overhead + 2 * ((value.value.text?.length ?? 0) + (value.value.base64?.length ?? 0))
  }
  if (value.kind === 'number') return overhead + 2 * value.literal.length
  return overhead
}

export interface CacheLimits {
  entries: number
  bytes: number
}

/**
 * 缓存超过上限（条数或字节）时，按离 `center`（刚取回的那一窗的显示位置）由远到近丢明细，丢到上限的
 * `CACHE_TRIM_TO`。不在当前显示里的（被筛掉的名字）最先丢。
 *
 * **有容器状态的子节点那一格不丢**（展开着的、折叠后留着状态的）：布局靠这一格判断子容器还能不能展开，
 * 丢了它，展开的子树会从行序列里消失、下面的行号整体前移，滚回来取到之后又插回去。
 * `keep` 那一格（当前节点所在的位置）也不丢：抽屉还在看它。
 */
export function trimCache(
  state: JsonTreeState,
  container: JsonContainer,
  center: number,
  keep: ChildId | number | null = null,
  limits: CacheLimits = { entries: CACHE_ENTRY_LIMIT, bytes: CACHE_BYTE_LIMIT },
): void {
  if (container.entries.size <= limits.entries && container.cacheBytes <= limits.bytes) return
  const targetEntries = limits.entries * CACHE_TRIM_TO
  const targetBytes = limits.bytes * CACHE_TRIM_TO
  const candidates: Array<{ id: ChildId | number; distance: number; cost: number }> = []

  if (container.kind === 'array') {
    for (const [index, entry] of container.entries) {
      if (index === keep || state.containers.has(indexChildKey(container.key, index))) continue
      candidates.push({ id: index, distance: Math.abs(index - center), cost: entryCost(entry) })
    }
  } else {
    for (const [id, entry] of container.entries) {
      if (id === keep || state.containers.has(nameChildKey(container.key, id))) continue
      const pos = positionOf(container, id)
      candidates.push({ id, distance: pos < 0 ? Infinity : Math.abs(pos - center), cost: entryCost(entry) })
    }
  }

  candidates.sort((a, b) => b.distance - a.distance)
  for (const candidate of candidates) {
    if (container.entries.size <= targetEntries && container.cacheBytes <= targetBytes) break
    if (container.kind === 'array' && typeof candidate.id === 'number') container.entries.delete(candidate.id)
    else if (container.kind === 'object' && typeof candidate.id === 'string') container.entries.delete(candidate.id)
    else continue
    container.cacheBytes -= candidate.cost
  }
}

/** 宽对象「按名称打开」的字段挂到对象下面。已经挂过的不重复挂，只更新值。 */
export function addOpened(
  state: JsonTreeState,
  container: ObjectContainer,
  name: RedisText,
  entry: JsonEntry,
  seq: number,
): void {
  const id = nameId(name)
  if (!container.opened.some((opened) => nameId(opened) === id)) {
    container.opened = [...container.opened, name]
    container.positions = null
  }
  setEntry(state, container.key, id, entry, seq)
}

/* ── 写入之后的本地状态 ─────────────────────────────── */

/**
 * 数组在 `at` 处插入一项（`delta = 1`），或删掉 `at` 处那一项（`delta = -1`）之后，把本地状态挪到新的下标上。
 *
 * **按下标的写没有并发保护**：写的是服务端此刻在这个下标上的那一项，别的客户端先动过这个数组的话，写到的未必是
 * 屏幕上那一行。所以写点及之后的明细不照搬，一律作废、让视口重取，界面显示服务端的真实状态 —— 只挪缓存会把错位掩盖掉。
 * 展开过的子容器（键、路径、面包屑里都带着下标）按平移后的下标保留，展开状态不丢；它们那一格的明细先留着撑住布局，
 * 记进 `recheck` 重新核对。写点之前的不动。被删的那一项连同子树丢掉。长度按 `seq` 记账。
 */
export function shiftArray(state: JsonTreeState, container: ArrayContainer, at: number, delta: 1 | -1, seq: number): void {
  const depth = container.trail.length
  if (delta < 0) {
    dropSubtree(state, indexChildKey(container.key, at))
    const gone = container.entries.get(at)
    if (gone) {
      container.entries.delete(at)
      container.cacheBytes -= entryCost(gone)
    }
  }
  const moves = (index: number) => (delta > 0 ? index >= at : index > at)

  // 先把要挪的容器全拿出来再按新键放回去：边挪边放会撞上还没挪走的旧键
  const renamed = new Map<string, string>()
  const moving: JsonContainer[] = []
  for (const candidate of state.containers.values()) {
    if (candidate.trail.length <= depth || !candidate.key.startsWith(container.key)) continue
    const step = candidate.trail[depth]
    if ('index' in step && moves(step.index)) moving.push(candidate)
  }
  for (const moved of moving) state.containers.delete(moved.key)
  for (const moved of moving) {
    const step = moved.trail[depth] as { index: number }
    const index = step.index + delta
    const oldPrefix = indexChildKey(container.key, step.index)
    const newPrefix = indexChildKey(container.key, index)
    const key = newPrefix + moved.key.slice(oldPrefix.length)
    renamed.set(moved.key, key)
    moved.key = key
    if (moved.parentKey?.startsWith(oldPrefix)) moved.parentKey = newPrefix + moved.parentKey.slice(oldPrefix.length)
    if (moved.trail.length === depth + 1) moved.childId = index
    moved.path = moved.path.map((segment, i) => (i === depth ? { index } : segment))
    moved.trail = moved.trail.map((one, i) => (i === depth ? { index } : one))
    // 挪过位的子容器在途的窗口是按旧下标的路径取的，回来也要丢掉
    moved.structureSeq = seq
    state.containers.set(key, moved)
  }
  state.expanded = new Set([...state.expanded].map((key) => renamed.get(key) ?? key))

  // 明细：写点之前原样；之后的只留底下有子容器的那几格（挪到新下标、记进 recheck），其余作废待取
  const entries = new Map<number, JsonEntry>()
  const recheck = new Set<number>()
  for (const [index, entry] of container.entries) {
    if (!moves(index)) {
      entries.set(index, entry)
      if (container.recheck.has(index)) recheck.add(index)
      continue
    }
    const moved = index + delta
    if (state.containers.has(indexChildKey(container.key, moved))) {
      entries.set(moved, entry)
      recheck.add(moved)
    } else {
      container.cacheBytes -= entryCost(entry)
    }
  }
  container.entries = entries
  container.recheck = recheck

  container.len = Math.max(0, container.len + delta)
  container.lenSeq = Math.max(container.lenSeq, seq)
  container.structureSeq = seq
}

/** 删掉对象的一个字段之后：从名单（或按名称打开的字段）里拿掉它，连同明细与子树。 */
export function removeObjectField(state: JsonTreeState, container: ObjectContainer, name: RedisText, seq: number): void {
  const id = nameId(name)
  dropSubtree(state, nameChildKey(container.key, id))
  const gone = container.entries.get(id)
  if (gone) {
    container.entries.delete(id)
    container.cacheBytes -= entryCost(gone)
  }
  if (container.listing.status === 'listed') {
    container.listing = { status: 'listed', names: container.listing.names.filter((one) => nameId(one) !== id) }
  }
  container.opened = container.opened.filter((one) => nameId(one) !== id)
  applyFilter(container)
  container.structureSeq = seq
}

/** 没有名单的对象（宽对象）上新增了字段：挂到「按名称打开」的字段里，明细由窗口去取。 */
export function openName(container: ObjectContainer, name: RedisText): void {
  const id = nameId(name)
  if (container.opened.some((one) => nameId(one) === id)) return
  container.opened = [...container.opened, name]
  container.positions = null
}

/**
 * 删掉显示位置 `at` 上的子节点之后，选中落到哪个兄弟上：先下一个（删完之后它就在 `at`），没有就前一个，都没有为 null
 * （由调用方退到父节点）。`parent` 是已经拿掉它之后的容器状态。
 */
export function siblingAfterRemoval(parent: JsonContainer, at: number): JsonStep | null {
  if (parent.kind === 'array') {
    const index = at < parent.len ? at : at - 1
    return index >= 0 ? { index } : null
  }
  const children = objectChildren(parent)
  const name = children[at] ?? children[at - 1]
  return name ? { name } : null
}

/**
 * 数组插入或删除一项之后，一个节点引用（当前节点）的新位置：在挪动范围里的下标跟着挪；
 * 落在被删的那一项（或它的子树）里返回 null，由调用方退到数组本身。
 */
export function shiftRef(ref: JsonNodeRef, array: JsonNodeRef, at: number, delta: 1 | -1): JsonNodeRef | null {
  const depth = array.trail.length
  if (ref.trail.length <= depth || !ref.key.startsWith(array.key)) return ref
  const step = ref.trail[depth]
  if (!('index' in step)) return ref
  if (delta < 0 && step.index === at) return null
  if (step.index < at) return ref
  return refOfTrail(ref.trail.map((one, i) => (i === depth ? { index: step.index + delta } : one)))
}

/* ── 行 ─────────────────────────────────────────────── */

export interface JsonNodeRow {
  kind: 'node'
  id: string
  key: string
  /** 根 0，根的子节点 1 */
  depth: number
  /** 根为 null */
  parent: JsonContainer | null
  step: JsonStep | null
  childId: ChildId | number | null
  /** undefined = 明细还没取到 */
  entry: JsonEntry | undefined
  expanded: boolean
}

/** 容器头部的辅助行：名单读取中 / 读取失败、宽对象的说明与入口、本地筛选、窗口读取失败。 */
export type JsonAuxRow =
  | { kind: 'loading'; id: string; depth: number; container: ObjectContainer }
  | { kind: 'listError'; id: string; depth: number; container: ObjectContainer; message: string }
  | { kind: 'wide'; id: string; depth: number; container: ObjectContainer }
  | { kind: 'filter'; id: string; depth: number; container: ObjectContainer }
  | { kind: 'windowError'; id: string; depth: number; container: JsonContainer; message: string }

export type JsonRow = JsonNodeRow | JsonAuxRow

export function refOfRow(row: JsonNodeRow): JsonNodeRef {
  return row.parent && row.step ? childRef(row.parent, row.step) : ROOT_REF
}

function auxRows(container: JsonContainer): JsonAuxRow[] {
  const depth = container.trail.length + 1
  const rows: JsonAuxRow[] = []
  if (container.kind === 'object') {
    const listing = container.listing
    const id = (kind: string) => `a${kind}:${container.key}`
    if (listing.status === 'loading') rows.push({ kind: 'loading', id: id('loading'), depth, container })
    else if (listing.status === 'error') {
      rows.push({ kind: 'listError', id: id('listError'), depth, container, message: listing.message })
    } else if (listing.status === 'tooWide' || listing.status === 'tooLarge') {
      rows.push({ kind: 'wide', id: id('wide'), depth, container })
    } else if (listing.names.length >= FILTER_MIN_FIELDS) {
      rows.push({ kind: 'filter', id: id('filter'), depth, container })
    }
  }
  if (container.windowError !== null) {
    rows.push({
      kind: 'windowError',
      id: `awindowError:${container.key}`,
      depth,
      container,
      message: container.windowError,
    })
  }
  return rows
}

/* ── 布局 ───────────────────────────────────────────── */

/** 一个展开的容器在行序列里占的那一段：头部辅助行、直接子节点，以及展开的子容器嵌进来的段。 */
interface Region {
  container: JsonContainer
  /** 本段第一行的行号 */
  start: number
  header: JsonAuxRow[]
  count: number
  /** 展开的子容器，按显示位置排序 */
  kids: Array<{ pos: number; region: Region }>
  size: number
}

export interface JsonTreeLayout {
  /** 总行数（根占一行） */
  readonly count: number
  rowAt(index: number): JsonRow | null
  /** 节点所在的行号；不可见（祖先折叠、被筛掉）为 -1 */
  indexOf(ref: Pick<JsonNodeRef, 'parentKey' | 'childId'>): number
}

const EMPTY_LAYOUT: JsonTreeLayout = { count: 0, rowAt: () => null, indexOf: () => -1 }

/**
 * 由状态建布局。只为展开的容器各建一段区间，行在 `rowAt` 里现算 ——
 * 建一次的开销与展开的容器数有关，与数组多长、名单多宽无关（筛选与位置表另有缓存）。
 */
export function buildLayout(state: JsonTreeState): JsonTreeLayout {
  const root = state.root
  if (root === undefined) return EMPTY_LAYOUT

  const byParent = new Map<string, JsonContainer[]>()
  for (const key of state.expanded) {
    const container = state.containers.get(key)
    if (!container || container.parentKey === null) continue
    const siblings = byParent.get(container.parentKey)
    if (siblings) siblings.push(container)
    else byParent.set(container.parentKey, [container])
  }

  const regions = new Map<string, Region>()

  function build(container: JsonContainer, start: number): Region {
    const header = auxRows(container)
    const count = childCount(container)
    const region: Region = { container, start, header, count, kids: [], size: 0 }
    const kids = (byParent.get(container.key) ?? [])
      .map((kid) => ({ kid, pos: positionOf(container, kid.childId) }))
      .filter(({ kid, pos }) => pos >= 0 && pos < count && isExpandable(entryOf(state, kid)))
      .sort((a, b) => a.pos - b.pos)
    let nested = 0
    for (const { kid, pos } of kids) {
      // 子容器的段紧跟在它自己那一行后面
      const sub = build(kid, start + header.length + pos + nested + 1)
      region.kids.push({ pos, region: sub })
      nested += sub.size
    }
    region.size = header.length + count + nested
    regions.set(container.key, region)
    return region
  }

  const rootContainer = state.containers.get(ROOT_KEY)
  const rootRegion =
    rootContainer && state.expanded.has(ROOT_KEY) && isExpandable(root) ? build(rootContainer, 1) : null

  function nodeRow(container: JsonContainer, pos: number): JsonNodeRow {
    const depth = container.trail.length + 1
    if (container.kind === 'array') {
      const key = indexChildKey(container.key, pos)
      const entry = container.entries.get(pos)
      return {
        kind: 'node',
        id: `n${key}`,
        key,
        depth,
        parent: container,
        step: { index: pos },
        childId: pos,
        entry,
        expanded: isOpen(key, entry),
      }
    }
    const name = objectChildren(container)[pos]
    const childId = nameId(name)
    const key = nameChildKey(container.key, childId)
    const entry = container.entries.get(childId)
    return {
      kind: 'node',
      id: `n${key}`,
      key,
      depth,
      parent: container,
      step: { name },
      childId,
      entry,
      expanded: isOpen(key, entry),
    }
  }

  function isOpen(key: string, entry: JsonEntry | undefined): boolean {
    return isExpandable(entry) && state.expanded.has(key) && state.containers.has(key)
  }

  function locate(region: Region, offset: number): JsonRow {
    if (offset < region.header.length) return region.header[offset]
    const rest = offset - region.header.length
    let nested = 0
    for (const kid of region.kids) {
      const kidRow = kid.pos + nested
      if (rest <= kidRow) return nodeRow(region.container, rest - nested)
      if (rest <= kidRow + kid.region.size) return locate(kid.region, rest - kidRow - 1)
      nested += kid.region.size
    }
    return nodeRow(region.container, rest - nested)
  }

  const count = 1 + (rootRegion?.size ?? 0)

  return {
    count,
    rowAt(index) {
      if (!Number.isInteger(index) || index < 0 || index >= count) return null
      if (index === 0) {
        return {
          kind: 'node',
          id: `n${ROOT_KEY}`,
          key: ROOT_KEY,
          depth: 0,
          parent: null,
          step: null,
          childId: null,
          entry: root,
          expanded: rootRegion !== null,
        }
      }
      return rootRegion ? locate(rootRegion, index - 1) : null
    },
    indexOf(ref) {
      if (ref.parentKey === null) return 0
      const region = regions.get(ref.parentKey)
      if (!region) return -1
      const pos = positionOf(region.container, ref.childId)
      if (pos < 0 || pos >= region.count) return -1
      let nested = 0
      for (const kid of region.kids) {
        if (kid.pos >= pos) break
        nested += kid.region.size
      }
      return region.start + region.header.length + pos + nested
    },
  }
}

/* ── 按需取数 ───────────────────────────────────────── */

export type JsonFetch =
  | { kind: 'object'; container: ObjectContainer; names: RedisText[] }
  | { kind: 'array'; container: ArrayContainer; block: number; start: number; count: number }

/** 在途请求的登记：对象按名字身份，数组按块号。同一项不发第二次。 */
export class FetchTracker {
  private readonly items = new Map<string, Set<ChildId | number>>()

  has(containerKey: string, item: ChildId | number): boolean {
    return this.items.get(containerKey)?.has(item) ?? false
  }

  add(containerKey: string, items: Iterable<ChildId | number>): void {
    let set = this.items.get(containerKey)
    if (!set) {
      set = new Set()
      this.items.set(containerKey, set)
    }
    for (const item of items) set.add(item)
  }

  delete(containerKey: string, items: Iterable<ChildId | number>): void {
    const set = this.items.get(containerKey)
    if (!set) return
    for (const item of items) set.delete(item)
    if (!set.size) this.items.delete(containerKey)
  }

  clear(): void {
    this.items.clear()
  }
}

/** 一次请求登记了哪些项。 */
export function fetchItems(fetch: JsonFetch): Array<ChildId | number> {
  return fetch.kind === 'array' ? [fetch.block] : fetch.names.map(nameId)
}

/**
 * 给定若干行号区间（先给视口、再给预取的外围：靠前的区间先排进计划），列出还没取到明细、也不在途的子节点，
 * 按容器归成请求：数组按对齐的块，对象按名字、每 `OBJECT_WINDOW_LIMIT` 个一批。
 * 窗口读取失败过的容器跳过，等用户点「重试」。
 */
export function planFetches(
  layout: JsonTreeLayout,
  ranges: ReadonlyArray<readonly [number, number]>,
  tracker: FetchTracker,
): JsonFetch[] {
  const blocks = new Map<ArrayContainer, number[]>()
  const names = new Map<ObjectContainer, RedisText[]>()
  const seen = new Set<string>()

  for (const [from, to] of ranges) {
    const first = Math.max(0, from)
    const last = Math.min(layout.count - 1, to)
    for (let index = first; index <= last; index += 1) {
      const row = layout.rowAt(index)
      if (!row || row.kind !== 'node' || !row.parent || !row.step) continue
      const parent = row.parent
      // 已经取到的不再取，除非是插入、删除之后待核对的那几格
      if (row.entry !== undefined && !(parent.kind === 'array' && parent.recheck.has(row.childId as number))) continue
      if (parent.windowError !== null) continue
      if (parent.kind === 'array' && typeof row.childId === 'number') {
        const block = Math.floor(row.childId / ARRAY_BLOCK)
        const mark = `${parent.key}\u0000${block}`
        if (seen.has(mark) || tracker.has(parent.key, block)) continue
        seen.add(mark)
        const list = blocks.get(parent)
        if (list) list.push(block)
        else blocks.set(parent, [block])
      } else if (parent.kind === 'object' && typeof row.childId === 'string' && 'name' in row.step) {
        if (seen.has(row.id) || tracker.has(parent.key, row.childId)) continue
        seen.add(row.id)
        const list = names.get(parent)
        if (list) list.push(row.step.name)
        else names.set(parent, [row.step.name])
      }
    }
  }

  const plans: JsonFetch[] = []
  for (const [container, list] of blocks) {
    for (const block of list) {
      const start = block * ARRAY_BLOCK
      const count = Math.min(ARRAY_BLOCK, container.len - start)
      if (count > 0) plans.push({ kind: 'array', container, block, start, count })
    }
  }
  for (const [container, list] of names) {
    for (let at = 0; at < list.length; at += OBJECT_WINDOW_LIMIT) {
      plans.push({ kind: 'object', container, names: list.slice(at, at + OBJECT_WINDOW_LIMIT) })
    }
  }
  return plans
}

/* ── 显示 ───────────────────────────────────────────── */

export type JsonPreview =
  /** 字符串：文本加引号；非 UTF-8 是十六进制、不加引号 */
  | { tone: 'string'; text: string; binary: boolean }
  /** 超过成员值上限、没随窗口取回的字符串 */
  | { tone: 'omitted' }
  /** 数字、布尔、null 的原文 */
  | { tone: 'literal'; text: string }
  | { tone: 'container'; text: string }

/**
 * 行里的值预览。数字是服务端回的字面量原文（大整数、`1.0`、`-0.0` 原样），布尔与 null 是 JSON 的写法；
 * 前端不对值做任何数值转换。容器展开后不再显示括号：子节点已经在下面了。
 */
export function jsonPreview(value: JsonValue, expanded: boolean): JsonPreview {
  switch (value.kind) {
    case 'object':
      return { tone: 'container', text: value.len === 0 ? '{}' : expanded ? '' : '{…}' }
    case 'array':
      return { tone: 'container', text: value.len === 0 ? '[]' : expanded ? '' : '[…]' }
    case 'string': {
      if (value.value === null) return { tone: 'omitted' }
      const binary = isBinaryText(value.value)
      const flat = previewLine(value.value)
      return { tone: 'string', text: binary ? flat : `"${flat}"`, binary }
    }
    case 'number':
      return { tone: 'literal', text: value.literal }
    case 'boolean':
      return { tone: 'literal', text: value.value ? 'true' : 'false' }
    case 'null':
      return { tone: 'literal', text: 'null' }
  }
}

/**
 * 字符串预览的那一行。先截一段再排版：滚动时每一帧都要为视口里的每一行算一次，而一个值可以有 64 KiB，
 * 非 UTF-8 的值写成十六进制还要再大三倍。
 */
function previewLine(value: RedisText): string {
  const head: RedisText =
    value.base64 !== null
      ? // 4 个 base64 字符是 3 个字节，十六进制写出来约 9 个字符
        { ...value, base64: value.base64.slice(0, Math.ceil(STRING_PREVIEW_CHARS / 9 + 1) * 4) }
      : { ...value, text: (value.text ?? '').slice(0, STRING_PREVIEW_CHARS * 2) }
  const clipped = head.base64 !== value.base64 || head.text !== value.text
  const line = toSingleLine(textOf(head), STRING_PREVIEW_CHARS)
  return clipped && !line.endsWith('…') ? `${line}…` : line
}

/**
 * 抽屉里显示的值；容器为 null（在树里展开看）。
 *
 * - 数字、布尔、null 给原文，同样不经过数值转换。
 * - 超过成员值上限没取的字符串，给「取回了 0 字节、共 `bytes` 字节」的截断值：这正是截断契约的意思，
 *   抽屉据此只读、写明大小，并给「加载完整值」。
 */
export function drawerValueOf(value: JsonValue): RedisText | null {
  switch (value.kind) {
    case 'string':
      return value.value ?? { text: '', base64: null, totalBytes: value.bytes }
    case 'number':
      return textValue(value.literal)
    case 'boolean':
      return textValue(value.value ? 'true' : 'false')
    case 'null':
      return textValue('null')
    default:
      return null
  }
}

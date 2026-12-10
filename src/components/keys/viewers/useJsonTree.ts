import { computed, onScopeDispose, ref, shallowRef, triggerRef } from 'vue'
import { toFault, type AppFault } from '@/api/invoke'
import {
  deleteJsonNode,
  getJsonArrayWindow,
  getJsonNode,
  getJsonObjectKeys,
  getJsonObjectWindow,
  jsonDisplayPath,
} from '@/api/redis'
import {
  addOpened,
  applyArrayWindow,
  applyFilter,
  applyObjectKeys,
  applyObjectWindow,
  buildLayout,
  childRef,
  createTreeState,
  dropSubtree,
  entryOf,
  FetchTracker,
  fetchItems,
  indexChildKey,
  isContainerValue,
  jsonNameLabel,
  nameChildKey,
  nameId,
  openContainer,
  openName,
  planFetches,
  positionOf,
  refOfTrail,
  removeObjectField,
  ROOT_KEY,
  ROOT_REF,
  setEntry,
  shiftArray,
  shiftRef,
  siblingAfterRemoval,
  type ChildId,
  type JsonContainer,
  type JsonFetch,
  type JsonNodeRef,
  type JsonTreeState,
  type ObjectContainer,
} from '@/lib/jsonTree'
import { classifyWriteFault, type JsonWriteEffect } from '@/lib/jsonWrite'
import { base64FromText, base64Of, textValue } from '@/lib/redisText'
import type { KeyId } from '@/lib/redisKey'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import type { JsonEntry, RedisText } from '@/types/ipc'

/** key 已不在或已不是 JSON：查看器发 `vanished`，由 KeyTab 重取元信息（同 Stream 的做法）。 */
export const JSON_KEY_CHANGED = 'redis.json_key_changed'

/** 这几个 code 说的是「目标节点本身」怎么了：就地改那一行的状态，不弹通知。 */
const NODE_STATE_BY_CODE: Readonly<Record<string, JsonEntry>> = {
  'redis.json_path_missing': { state: 'missing' },
  'redis.json_node_changed': { state: 'stale' },
  'redis.json_path_unaddressable': { state: 'unaddressable' },
}

const JSON_KEYS_TOO_LARGE = 'redis.json_keys_too_large'

/** 取数计划的节流间隔：滚动时最多这么久排一次，停下后再补最后一次。 */
const PUMP_INTERVAL_MS = 60
/** 视口上下各预取多少行，慢慢滚动时行出现之前明细已经在了。 */
const PREFETCH_ROWS = 60
/** 同时在途的窗口请求上限：拖着滚动条掠过的块不该堆成一长串还在路上的请求，计划总是按当前位置重排。 */
const MAX_ACTIVE_FETCHES = 4
/** 本地筛选的防抖。20 万个名字筛一遍是几十毫秒，不该每敲一个字就来一次。 */
const FILTER_DEBOUNCE_MS = 160

export type JsonTreeStatus =
  | { status: 'loading' }
  | { status: 'ready' }
  | { status: 'error'; message: string }
  /** key 已不在或已不是 JSON：已经发了 `vanished`，KeyTab 会按元信息切走；还是 JSON 时可以重新读取 */
  | { status: 'gone'; message: string }

export interface JsonTreeOptions {
  sessionId: string
  keyName: KeyId
  onVanished: () => void
}

/**
 * JSON 树的读取与状态。纯逻辑在 `lib/jsonTree.ts`，这里管 IPC、在途去重、节流、错误落点与选中。
 *
 * 状态是一个 `shallowRef` 装的可变对象，改完 `triggerRef`：名单可能有 20 万个名字、
 * 数组明细可能有上万格，不让 Vue 给它们逐个做响应式代理。见 doc/frontend/json-viewer.md「状态」。
 */
export function useJsonTree(options: JsonTreeOptions) {
  const { sessionId, keyName } = options
  const ui = useUiStore()

  const state = shallowRef<JsonTreeState>(createTreeState())
  const status = shallowRef<JsonTreeStatus>({ status: 'loading' })
  /** 当前节点：面包屑、抽屉、「复制路径」都看它 */
  const selection = shallowRef<JsonNodeRef | null>(null)
  /** 递增一次 = 请视图把当前节点滚进视口（按名称打开、点面包屑之后） */
  const revealTick = shallowRef(0)
  /** 有删除在途：新的删除一律忽略（按住 Delete 的自动重复、连点） */
  const removing = ref(false)
  /**
   * 删除之后选中退到了父节点（没有兄弟可选）：键盘 Delete 不能顺手把父节点也删了。用户自己挪一次选中就解除；
   * 右键菜单里的「删除」是明确的意图，不受它挡。
   */
  const removeGuard = shallowRef<string | null>(null)
  const layout = computed(() => buildLayout(state.value))

  /**
   * 重新读取时递增。在途请求回来时代数变了就丢弃 —— 那是上一棵树的结果。
   * 同一代里还要核对容器对象没换过（`isCurrent`）：节点刷新、变了种类时容器会被丢掉重建。
   */
  let epoch = 0
  /** 全局请求序号：数组长度以序号最大的那次为准（`setArrayLen`） */
  let seq = 0
  const nextSeq = () => (seq += 1)

  const tracker = new FetchTracker()
  /**
   * 名单请求在途的对象容器。按容器对象登记，不按节点键：刷新节点、节点经父窗口换了种类再展开时，
   * 同一个键下是一个新容器，它的名单必须照取；旧请求回来时 `isCurrent` 会把它丢掉。
   */
  let listing = new WeakSet<ObjectContainer>()
  let active = 0
  let visibleRange: [number, number] = [0, -1]
  let pumpTimer: ReturnType<typeof setTimeout> | undefined
  const filterTimers = new Map<string, ReturnType<typeof setTimeout>>()

  function touch() {
    keepSelectionReachable()
    triggerRef(state)
  }

  function isCurrent(mine: number, container: JsonContainer): boolean {
    return mine === epoch && state.value.containers.get(container.key) === container
  }

  /**
   * 以单个节点为目标的请求（`refreshNode`、`refreshEntry`）发出之后，它所在的容器改过结构（插入、删除挪了下标，
   * 或者这个容器本身被挪到了新下标上 —— 挪过位的容器同样记了序号）：回来的结果是按旧路径取的，丢掉。
   * 对象新增、删除字段也会记序号，这时同一对象下别的字段的刷新也会被丢掉 —— 宁可少更新一次，不错放。
   */
  function movedSince(ref: JsonNodeRef, order: number): boolean {
    if (ref.parentKey === null) return false
    const parent = state.value.containers.get(ref.parentKey)
    return parent !== undefined && order < parent.structureSeq
  }

  function stopAll() {
    epoch += 1
    tracker.clear()
    listing = new WeakSet()
    active = 0
    clearTimeout(pumpTimer)
    pumpTimer = undefined
    for (const timer of filterTimers.values()) clearTimeout(timer)
    filterTimers.clear()
  }

  onScopeDispose(stopAll)

  function vanish(fault: AppFault) {
    stopAll()
    status.value = { status: 'gone', message: fault.text }
    options.onVanished()
  }

  /**
   * 目标节点本身出了状况：key 没了就发 `vanished`；路径不在、种类变了、服务端不认路径，
   * 就把这个节点在父容器里的那一格改成对应状态（子树随之丢掉）。返回是否已处理。
   */
  function nodeFault(ref: JsonNodeRef, fault: AppFault): boolean {
    if (fault.code === JSON_KEY_CHANGED) {
      vanish(fault)
      return true
    }
    const entry = NODE_STATE_BY_CODE[fault.code]
    if (!entry) return false
    setEntry(state.value, ref.parentKey, ref.childId, entry, nextSeq())
    touch()
    return true
  }

  /* ── 根 ─────────────────────────────────────────────── */

  async function load() {
    stopAll()
    const mine = epoch
    state.value = createTreeState()
    status.value = { status: 'loading' }
    selection.value = null
    try {
      const entry = await getJsonNode(sessionId, keyName, [])
      if (mine !== epoch) return
      setEntry(state.value, null, null, entry, nextSeq())
      status.value = { status: 'ready' }
      selection.value = ROOT_REF
      // 根是容器就直接展开：打开一个 JSON key 想看的就是它里面
      expand(ROOT_REF)
      touch()
    } catch (error) {
      if (mine !== epoch) return
      const fault = toFault(error)
      if (fault.code === JSON_KEY_CHANGED) vanish(fault)
      else status.value = { status: 'error', message: fault.text }
    }
  }

  /* ── 展开与折叠 ─────────────────────────────────────── */

  function expand(ref: JsonNodeRef) {
    const entry = entryOf(state.value, ref)
    if (entry?.state !== 'ok' || !isContainerValue(entry.value) || entry.value.len === 0) return
    const container = openContainer(state.value, ref, entry.value)
    touch()
    if (container.kind === 'object' && container.listing.status === 'loading') void list(container, false)
    schedulePump()
  }

  /** 折叠时容器状态留着，再展开不重取。当前节点在被折叠的子树里时移到被折叠的节点上，否则它就看不见了。 */
  function collapse(ref: JsonNodeRef) {
    state.value.expanded.delete(ref.key)
    const current = selection.value
    if (current && current.key !== ref.key && current.key.startsWith(ref.key)) selection.value = ref
    touch()
  }

  function toggle(ref: JsonNodeRef) {
    if (state.value.expanded.has(ref.key)) collapse(ref)
    else expand(ref)
  }

  /* ── 对象的名单 ─────────────────────────────────────── */

  async function list(container: ObjectContainer, force: boolean) {
    if (listing.has(container)) return
    listing.add(container)
    const mine = epoch
    const order = nextSeq()
    /** 发出之后这个对象改过结构（新增、删除了字段，或被挪到了新下标上）：这份名单是旧的，回来丢掉再取一次 */
    let again = false
    try {
      const result = await getJsonObjectKeys(sessionId, keyName, container.path, force)
      if (!isCurrent(mine, container)) return
      if (order < container.structureSeq) {
        again = true
        return
      }
      applyObjectKeys(container, result)
      touch()
      schedulePump()
    } catch (error) {
      if (!isCurrent(mine, container)) return
      const fault = toFault(error)
      if (nodeFault(container, fault)) return
      if (fault.code === JSON_KEYS_TOO_LARGE) {
        // 名单按字节超限：数量没超也列不出来，只剩按名称打开
        container.listing = { status: 'tooLarge', message: fault.text }
      } else if (force && container.listing.status === 'tooWide') {
        // 「仍然列出」失败：说明还在原处，入口留着可以再试
        container.listing = { ...container.listing, forcing: false }
        ui.notifyError(fault, t.json.wide.forceFailed)
      } else {
        container.listing = { status: 'error', message: fault.text }
      }
      touch()
    } finally {
      listing.delete(container)
      if (again && isCurrent(mine, container)) void list(container, force)
    }
  }

  /** 「仍然列出」：后端只在没超过硬门槛时才列（`canForce`）。 */
  function forceList(container: ObjectContainer) {
    const current = container.listing
    if (current.status !== 'tooWide' || !current.canForce || current.forcing) return
    container.listing = { ...current, forcing: true }
    container.forced = true
    touch()
    void list(container, true)
  }

  function retryList(container: ObjectContainer) {
    container.listing = { status: 'loading' }
    touch()
    void list(container, false)
  }

  /**
   * 「按名称打开」：宽对象没有名单，用户输入名字、按名字取一格明细。
   * 有这个字段就挂到对象下面并选中；没有就照实说。输入是文本：二进制名字敲不出来，同 Key 改名。
   */
  async function openByName(container: ObjectContainer) {
    // 代数在打开对话框之前记：对话框开着时标签页关掉、树重新读取了，回答就作废，不发请求也不报「没有这个字段」
    const mine = epoch
    const answer = await ui.prompt({
      title: t.json.openByName.title,
      fields: [{ name: 'name', label: t.json.openByName.label, mono: true }],
      confirmText: t.common.open,
    })
    if (!answer || !isCurrent(mine, container)) return
    const name = textValue(answer.name)
    const order = nextSeq()
    // 发出之后这个对象被挪到了新下标上（它在一个数组里、那个数组插入或删除了一项）：结果是按旧路径取的，丢掉
    const outdated = () => !isCurrent(mine, container) || order < container.structureSeq
    try {
      const [entry] = await getJsonObjectWindow(sessionId, keyName, container.path, [base64FromText(answer.name)])
      if (outdated()) return
      if (!entry || entry.state === 'missing') {
        ui.notify('warn', t.json.openByName.missing(jsonNameLabel(name)))
        return
      }
      addOpened(state.value, container, name, entry, nextSeq())
      touch()
      selectAndReveal(childRef(container, { name }))
    } catch (error) {
      if (outdated()) return
      const fault = toFault(error)
      if (!nodeFault(container, fault)) ui.notifyError(fault, t.json.openByName.failed)
    }
  }

  /** 输入框边打边记，筛选防抖后再算。 */
  function setFilter(container: ObjectContainer, text: string) {
    container.filter = text
    const key = container.key
    clearTimeout(filterTimers.get(key))
    filterTimers.set(
      key,
      setTimeout(() => {
        filterTimers.delete(key)
        if (state.value.containers.get(key) !== container) return
        applyFilter(container)
        touch()
        schedulePump()
      }, FILTER_DEBOUNCE_MS),
    )
  }

  /* ── 窗口 ───────────────────────────────────────────── */

  /** 视图报告视口里的行号区间；取数按它节流地排计划。 */
  function setRange(first: number, last: number) {
    visibleRange = [first, last]
    schedulePump()
  }

  /** 节流而不是防抖：持续滚动时每隔一段排一次，不必等停下来。 */
  function schedulePump() {
    if (pumpTimer !== undefined) return
    pumpTimer = setTimeout(() => {
      pumpTimer = undefined
      pump()
    }, PUMP_INTERVAL_MS)
  }

  function pump() {
    if (status.value.status !== 'ready' || active >= MAX_ACTIVE_FETCHES) return
    const [first, last] = visibleRange
    // 视口先排，再排上下的预取
    const plans = planFetches(
      layout.value,
      [
        [first, last],
        [first - PREFETCH_ROWS, last + PREFETCH_ROWS],
      ],
      tracker,
    )
    for (const plan of plans) {
      if (active >= MAX_ACTIVE_FETCHES) break
      void fetchWindow(plan)
    }
  }

  /** 当前节点在这个容器下面时，它（或它的祖先）在容器里的身份：缓存修剪不能把这一格丢掉，抽屉还在看它。 */
  function selectedChildUnder(container: JsonContainer): ChildId | number | null {
    const current = selection.value
    if (!current || current.trail.length <= container.trail.length || !current.key.startsWith(container.key)) {
      return null
    }
    const step = current.trail[container.trail.length]
    return 'index' in step ? step.index : nameId(step.name)
  }

  async function fetchWindow(plan: JsonFetch) {
    const mine = epoch
    const container = plan.container
    const items = fetchItems(plan)
    // 按发出时的键登记与注销：数组插入、删除之后，挪过位的子容器换了键
    const trackKey = container.key
    tracker.add(trackKey, items)
    active += 1
    const order = nextSeq()
    /** 容器被换掉了，或者请求发出之后本地改过结构（插入、删除、新增字段）：这一窗作废，pump 会按新结构重排 */
    const outdated = () => !isCurrent(mine, container) || order < container.structureSeq
    try {
      if (plan.kind === 'array') {
        const window = await getJsonArrayWindow(sessionId, keyName, container.path, plan.start, plan.count)
        if (outdated()) return
        applyArrayWindow(state.value, plan.container, plan.start, window, order, selectedChildUnder(plan.container))
      } else {
        const entries = await getJsonObjectWindow(sessionId, keyName, container.path, plan.names.map(base64Of))
        if (outdated()) return
        applyObjectWindow(state.value, plan.container, plan.names, entries, order, selectedChildUnder(plan.container))
      }
      touch()
    } catch (error) {
      if (outdated()) return
      const fault = toFault(error)
      if (!nodeFault(container, fault)) {
        // 不再自动重取：滚动会反复撞上同一个错误。头部给「重试」
        container.windowError = fault.text
        touch()
      }
    } finally {
      if (mine === epoch) {
        active -= 1
        tracker.delete(trackKey, items)
        schedulePump()
      }
    }
  }

  function retryWindow(container: JsonContainer) {
    container.windowError = null
    touch()
    schedulePump()
  }

  /* ── 单个节点 ───────────────────────────────────────── */

  /**
   * 重读一个节点（「已过时」行的刷新、右键「刷新此节点」）。它下面展开过的结构可能已经对不上，
   * 整棵子树丢掉；原来是展开的，就按新值重新展开（对象重取名单）。
   */
  async function refreshNode(ref: JsonNodeRef) {
    const mine = epoch
    const order = nextSeq()
    try {
      const entry = await getJsonNode(sessionId, keyName, ref.path)
      if (mine !== epoch || movedSince(ref, order)) return
      const reopen = state.value.expanded.has(ref.key)
      dropSubtree(state.value, ref.key)
      setEntry(state.value, ref.parentKey, ref.childId, entry, nextSeq())
      touch()
      if (reopen) expand(ref)
    } catch (error) {
      if (mine !== epoch || movedSince(ref, order)) return
      const fault = toFault(error)
      if (!nodeFault(ref, fault)) ui.notifyError(fault, t.json.refreshFailed)
    }
  }

  /* ── 写入之后 ─────────────────────────────────────── */

  /**
   * 只重读一个节点的值摘要（它在父容器里的那一格），不动它下面展开的结构：还是同一种容器时子树留着，
   * 数组顺便更新长度（`setEntry`）。写入之后用它，展开状态与滚动位置都保得住；`refreshNode` 会把子树整个丢掉重来。
   */
  async function refreshEntry(ref: JsonNodeRef): Promise<void> {
    const mine = epoch
    const order = nextSeq()
    try {
      const entry = await getJsonNode(sessionId, keyName, ref.path)
      if (mine !== epoch || movedSince(ref, order)) return
      setEntry(state.value, ref.parentKey, ref.childId, entry, nextSeq())
      touch()
      schedulePump()
    } catch (error) {
      if (mine !== epoch || movedSince(ref, order)) return
      const fault = toFault(error)
      if (!nodeFault(ref, fault)) ui.notifyError(fault, t.json.refreshFailed)
    }
  }

  /** 展开一个容器并等到对象的名单回来：写入之后要把新的子节点选中、滚进视口，得等它出现在行里。 */
  async function expandAndWait(ref: JsonNodeRef): Promise<void> {
    if (state.value.expanded.has(ref.key)) return
    const entry = entryOf(state.value, ref)
    if (entry?.state !== 'ok' || !isContainerValue(entry.value) || entry.value.len === 0) return
    const container = openContainer(state.value, ref, entry.value)
    touch()
    if (container.kind === 'object' && container.listing.status === 'loading') await list(container, false)
    schedulePump()
  }

  /**
   * 新增的字段要出现在行里才能选中它：被本地筛选挡住就清掉筛选；对象没有名单（宽对象，或者新增之后正好超过门槛）
   * 就挂到按名称打开的字段里。名单读取失败、还在读时摆不进去，返回 false。
   */
  function ensureShown(containerRef: JsonNodeRef, name: RedisText): boolean {
    const container = state.value.containers.get(containerRef.key)
    if (container?.kind !== 'object') return false
    const id = nameId(name)
    if (positionOf(container, id) >= 0) return true
    if (container.filter && container.listing.status === 'listed') {
      container.filter = ''
      applyFilter(container)
    } else if (container.listing.status === 'tooWide' || container.listing.status === 'tooLarge') {
      openName(container, name)
    }
    touch()
    return positionOf(container, id) >= 0
  }

  /** 数组插入或删除一项之后，当前节点跟着挪到新下标；落在被删的那一项里就退到数组本身。 */
  function shiftSelection(array: JsonNodeRef, at: number, delta: 1 | -1) {
    const current = selection.value
    if (!current) return
    const moved = shiftRef(current, array, at, delta)
    if (moved !== current) selection.value = moved ?? array
  }

  /**
   * 对话框里的写成功之后，树跟着变。尽量不动展开状态与滚动位置：
   * - 修改值：只重读这个节点。
   * - 新增字段：有名单的重取名单（服务端决定新字段排在哪：插入序，Dragonfly 是字典序）；宽对象把它挂到按名称打开的字段里。
   *   再重读这个对象（字段数），没展开就展开，选中新字段。
   * - 插入元素：本地把插入点之后的各项挪一位（明细、展开的子树都跟着挪），再重读数组（长度），选中新元素。
   */
  async function afterWrite(effect: JsonWriteEffect): Promise<void> {
    const current = state.value
    if (effect.kind === 'edit') {
      await refreshEntry(effect.ref)
      return
    }
    if (effect.kind === 'addField') {
      const container = current.containers.get(effect.container.key)
      if (container?.kind === 'object') {
        // 在途的窗口是按旧名单排的
        container.structureSeq = nextSeq()
        if (container.listing.status === 'listed') await list(container, container.forced)
        else openName(container, effect.name)
        touch()
      }
      await refreshEntry(effect.container)
      await expandAndWait(effect.container)
      if (ensureShown(effect.container, effect.name)) {
        selectAndReveal(childRef(effect.container, { name: effect.name }))
      } else {
        // 名单读取失败、还在读：新字段摆不进行里，选中不能落在看不见的节点上
        selectAndReveal(effect.container)
        ui.notify('info', t.json.write.addedHidden(jsonNameLabel(effect.name) || t.json.emptyName))
      }
      return
    }
    const container = current.containers.get(effect.array.key)
    let at = effect.index
    if (container?.kind === 'array') {
      at ??= container.len
      shiftArray(current, container, at, 1, nextSeq())
      shiftSelection(effect.array, at, 1)
      touch()
    }
    await refreshEntry(effect.array)
    await expandAndWait(effect.array)
    if (at === null) {
      // 追加到一个没展开过的数组：新元素是最后一项
      const entry = entryOf(state.value, effect.array)
      at = entry?.state === 'ok' && entry.value.kind === 'array' ? entry.value.len - 1 : -1
    }
    if (at >= 0) selectAndReveal(childRef(effect.array, { index: at }))
  }

  /**
   * 删除一个非根节点（行级动作，确认由调用方做）。同一时刻只跑一个：有删除在途时新的删除直接忽略。
   *
   * 成功后本地拿掉它（数组里之后的各项挪一位、明细作废重取，见 `shiftArray`），再重读父节点。
   * 选中原来在被删的节点（或它的子树）里：落到下一个兄弟，没有就前一个，都没有才退到父节点 —— 这时挂上 `removeGuard`，
   * 键盘 Delete 不会顺手把父节点也删了。选中在别处、在同一个数组后面的项上，就跟着挪。
   *
   * 失败：key 没了直接 `vanished`；目标已不在、已变了种类就说明；其余（超时这类结果不明的）照写句子与 detail。
   * 除 key 没了以外一律重读父节点 —— 删没删掉说不准时，界面要显示服务端此刻的样子，不能让用户对着旧的一行再按一次。
   */
  async function removeNode(ref: JsonNodeRef): Promise<boolean> {
    const last = ref.trail[ref.trail.length - 1]
    if (ref.parentKey === null || !last || removing.value) return false
    const parentRef = refOfTrail(ref.trail.slice(0, -1))
    const mine = epoch
    removing.value = true
    try {
      try {
        await deleteJsonNode(sessionId, keyName, ref.path)
      } catch (error) {
        if (mine !== epoch) return false
        const fault = toFault(error)
        const kind = classifyWriteFault(fault.code)
        if (kind === 'keyGone') {
          vanish(fault)
          return false
        }
        if (kind === 'targetGone') ui.notify('warn', t.json.write.targetGone(fault.message), fault.detail)
        else ui.notifyError(fault, t.common.deleteFailed)
        await refreshNode(parentRef)
        return false
      }
      if (mine !== epoch) return true
      const current = state.value
      const parent = current.containers.get(ref.parentKey)
      const selected = selection.value
      const wasSelected = selected !== null && selected.key.startsWith(ref.key)
      const seq = nextSeq()
      let at = -1
      if (parent?.kind === 'array' && 'index' in last) {
        at = last.index
        shiftArray(current, parent, at, -1, seq)
        if (!wasSelected) shiftSelection(parentRef, at, -1)
      } else if (parent?.kind === 'object' && 'name' in last) {
        at = positionOf(parent, nameId(last.name))
        removeObjectField(current, parent, last.name, seq)
      }
      if (wasSelected) {
        const sibling = parent && at >= 0 ? siblingAfterRemoval(parent, at) : null
        selection.value = sibling ? childRef(parentRef, sibling) : parentRef
        removeGuard.value = sibling ? null : parentRef.key
        revealTick.value += 1
      }
      touch()
      await refreshEntry(parentRef)
      return true
    } finally {
      removing.value = false
    }
  }

  /** 键盘 Delete 该不该挡：选中是删除之后退回来的父节点、用户还没挪过选中。 */
  function isRemoveGuarded(ref: JsonNodeRef): boolean {
    return removeGuard.value === ref.key
  }

  /** 路径文本一律来自后端（`jsonDisplayPath`），前端不拼 JSONPath。 */
  async function copyPath(ref: JsonNodeRef) {
    try {
      const text = await jsonDisplayPath(ref.path)
      await navigator.clipboard.writeText(text)
      ui.notify('ok', t.json.pathCopied, text)
    } catch (error) {
      ui.notifyError(error, t.common.copyFailed)
    }
  }

  /* ── 选中 ───────────────────────────────────────────── */

  function select(ref: JsonNodeRef) {
    selection.value = ref
    removeGuard.value = null
  }

  function selectAndReveal(ref: JsonNodeRef) {
    selection.value = ref
    removeGuard.value = null
    revealTick.value += 1
  }

  /**
   * 当前节点连不上了就退到还连得上的最近祖先：所在的容器被丢掉（刷新、变了种类），
   * 或者数组变短、下标已经越界（容器还在，那一格没了）。否则面包屑指着一个树上找不到的节点，
   * 抽屉也永远「正在读取」。沿路径逐段核对，每段只拼键，不建引用。
   */
  function keepSelectionReachable() {
    const current = selection.value
    if (!current) return
    const containers = state.value.containers
    let key = ROOT_KEY
    let depth = 0
    for (const step of current.trail) {
      const container = containers.get(key)
      if (!container) break
      if ('index' in step) {
        if (container.kind !== 'array' || step.index >= container.len) break
        key = indexChildKey(key, step.index)
      } else {
        if (container.kind !== 'object') break
        key = nameChildKey(key, nameId(step.name))
      }
      depth += 1
    }
    if (depth === current.trail.length) return
    selection.value = current.trail.slice(0, depth).reduce(childRef, ROOT_REF)
  }

  return {
    status,
    layout,
    selection,
    revealTick,
    load,
    expand,
    collapse,
    toggle,
    forceList,
    retryList,
    openByName,
    setFilter,
    setRange,
    retryWindow,
    refreshNode,
    refreshEntry,
    afterWrite,
    removeNode,
    removing,
    isRemoveGuarded,
    copyPath,
    select,
    selectAndReveal,
    /** 节点当前的值（从状态里现取，读它的 computed 会随状态更新） */
    entryOf: (ref: Pick<JsonNodeRef, 'parentKey' | 'childId'>) => entryOf(state.value, ref),
    /** 展开过的容器（行上的计数要用它的最新长度） */
    containerOf: (key: string) => state.value.containers.get(key),
  }
}

export type JsonTreeModel = ReturnType<typeof useJsonTree>

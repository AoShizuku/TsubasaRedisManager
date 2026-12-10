import { computed, onScopeDispose, shallowRef, triggerRef } from 'vue'
import { toFault, type AppFault } from '@/api/invoke'
import {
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
  planFetches,
  ROOT_KEY,
  ROOT_REF,
  setEntry,
  type ChildId,
  type JsonContainer,
  type JsonFetch,
  type JsonNodeRef,
  type JsonTreeState,
  type ObjectContainer,
} from '@/lib/jsonTree'
import { base64FromText, base64Of, textValue } from '@/lib/redisText'
import type { KeyId } from '@/lib/redisKey'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import type { JsonEntry } from '@/types/ipc'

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
    try {
      const result = await getJsonObjectKeys(sessionId, keyName, container.path, force)
      if (!isCurrent(mine, container)) return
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
    }
  }

  /** 「仍然列出」：后端只在没超过硬门槛时才列（`canForce`）。 */
  function forceList(container: ObjectContainer) {
    const current = container.listing
    if (current.status !== 'tooWide' || !current.canForce || current.forcing) return
    container.listing = { ...current, forcing: true }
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
    try {
      const [entry] = await getJsonObjectWindow(sessionId, keyName, container.path, [base64FromText(answer.name)])
      if (!isCurrent(mine, container)) return
      if (!entry || entry.state === 'missing') {
        ui.notify('warn', t.json.openByName.missing(jsonNameLabel(name)))
        return
      }
      addOpened(state.value, container, name, entry, nextSeq())
      touch()
      selectAndReveal(childRef(container, { name }))
    } catch (error) {
      if (!isCurrent(mine, container)) return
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
    tracker.add(container.key, items)
    active += 1
    const order = nextSeq()
    try {
      if (plan.kind === 'array') {
        const window = await getJsonArrayWindow(sessionId, keyName, container.path, plan.start, plan.count)
        if (!isCurrent(mine, container)) return
        applyArrayWindow(state.value, plan.container, plan.start, window, order, selectedChildUnder(plan.container))
      } else {
        const entries = await getJsonObjectWindow(sessionId, keyName, container.path, plan.names.map(base64Of))
        if (!isCurrent(mine, container)) return
        applyObjectWindow(state.value, plan.container, plan.names, entries, order, selectedChildUnder(plan.container))
      }
      touch()
    } catch (error) {
      if (!isCurrent(mine, container)) return
      const fault = toFault(error)
      if (!nodeFault(container, fault)) {
        // 不再自动重取：滚动会反复撞上同一个错误。头部给「重试」
        container.windowError = fault.text
        touch()
      }
    } finally {
      if (mine === epoch) {
        active -= 1
        tracker.delete(container.key, items)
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
    try {
      const entry = await getJsonNode(sessionId, keyName, ref.path)
      if (mine !== epoch) return
      const reopen = state.value.expanded.has(ref.key)
      dropSubtree(state.value, ref.key)
      setEntry(state.value, ref.parentKey, ref.childId, entry, nextSeq())
      touch()
      if (reopen) expand(ref)
    } catch (error) {
      if (mine !== epoch) return
      const fault = toFault(error)
      if (!nodeFault(ref, fault)) ui.notifyError(fault, t.json.refreshFailed)
    }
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
  }

  function selectAndReveal(ref: JsonNodeRef) {
    selection.value = ref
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

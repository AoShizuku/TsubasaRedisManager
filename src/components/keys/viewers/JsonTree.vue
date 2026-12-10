<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import CtxMenu from '@/components/ui/CtxMenu.vue'
import Icon from '@/components/ui/Icon.vue'
import MenuItem from '@/components/ui/MenuItem.vue'
import { formatBytes } from '@/lib/format'
import {
  isExpandable,
  jsonNameLabel,
  jsonPreview,
  refOfContainer,
  refOfRow,
  type JsonAuxRow,
  type JsonEditTarget,
  type JsonNodeRef,
  type JsonNodeRow,
  type JsonPreview,
  type JsonRow,
  type ObjectContainer,
} from '@/lib/jsonTree'
import { writeActionsOf, type JsonWriteRequest, type WriteAction } from '@/lib/jsonWrite'
import { treeRowHeight } from '@/lib/rowHeight'
import { anchorFromScroll, clampAnchor, revealAnchor, rowWindow, scrollTopForAnchor } from '@/lib/virtualScroll'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import type { JsonTreeModel } from './useJsonTree'

/**
 * JSON 树的虚拟列表。行由 `layout.rowAt` 按行号现算，这里只画视口附近的几十行，
 * 并把视口区间报给 `useJsonTree` 去按需取明细。见 doc/frontend/json-viewer.md「虚拟化」。
 *
 * 行复用 Key 树的 `.trow` / `.tw`：行高（`--h-tree`）、缩进单位与参考线是同一套。
 */
const props = defineProps<{ tree: JsonTreeModel; readonly: boolean }>()
const emit = defineEmits<{
  /** 「以文本编辑 / 查看」：根由 JsonViewer 切到文本视图，其余开对话框 */
  editText: [target: JsonEditTarget]
  /** 修改值、新增字段、插入元素：JsonViewer 开写的对话框 */
  write: [request: JsonWriteRequest]
  /** 删除一个非根节点（确认由 JsonViewer 按设置做） */
  remove: [ref: JsonNodeRef]
  /** 以这个节点的路径为起点查询：JsonViewer 切到查询视图 */
  query: [ref: JsonNodeRef]
}>()

const settings = useSettingsStore()
const ui = useUiStore()

const OVERSCAN = 10

const rowHeight = computed(() => treeRowHeight(settings.state.density))
const scroller = ref<HTMLElement | null>(null)
/**
 * 滚动位置的依据：视口顶边落在第几行（可带小数）。行数、视口、行高变了都不动它，
 * 由它反推 scrollTop —— 压缩滚动区时只存 scrollTop 会让视口随行数漂移，见 lib/virtualScroll.ts。
 */
const anchor = ref(0)
/** 容器此刻真实的 scrollTop，只用来把行摆进视口 */
const scrollTop = ref(0)
const viewport = ref(0)

const layout = computed(() => props.tree.layout.value)
const geometry = computed(() => ({
  count: layout.value.count,
  rowHeight: rowHeight.value,
  viewport: viewport.value,
}))
const win = computed(() =>
  rowWindow({ ...geometry.value, anchor: anchor.value, scrollTop: scrollTop.value, overscan: OVERSCAN }),
)

/** 节点行显示用的东西，在这里一次算好，模板只取。 */
interface NodeView {
  /** 字段名的显示文本；根与数组项为空 */
  name: string
  binaryName: boolean
  preview: JsonPreview | null
  /** 节点种类：JSON 的词，不翻译；弱化的文字标注，不上类型色（visual-language「类型色只出现在三处」） */
  kind: string | null
  size: string | null
}

const visible = computed(() => {
  const { first, last, shift } = win.value
  const out: Array<{ index: number; row: JsonRow; top: number; view: NodeView | null }> = []
  for (let index = first; index <= last; index += 1) {
    const row = layout.value.rowAt(index)
    if (!row) continue
    const view = row.kind === 'node' ? viewOf(row) : null
    out.push({ index, row, top: index * rowHeight.value - shift, view })
  }
  return out
})

/* 视口区间与布局变了都要报：展开一个数组时视口没动，但下面出来的是一批还没取的行 */
watch(
  () => [win.value.visibleFirst, win.value.visibleLast, layout.value] as const,
  ([first, last]) => props.tree.setRange(first, last),
  { immediate: true },
)

/** 按锚点设回 scrollTop 之后的那个值：它引起的 scroll 事件不再反算锚点（取整过的 scrollTop 会让锚点一点点漂） */
let programmatic: number | null = null

function onScroll() {
  const el = scroller.value
  if (!el) return
  scrollTop.value = el.scrollTop
  if (programmatic !== null && el.scrollTop === programmatic) {
    programmatic = null
    return
  }
  programmatic = null
  anchor.value = anchorFromScroll({ ...geometry.value, scrollTop: el.scrollTop })
}

/** 把视口顶边放到第 `next` 行，并把 scrollTop 按当前的行数与视口摆过去。 */
function applyAnchor(next: number) {
  anchor.value = clampAnchor({ ...geometry.value, anchor: next })
  const el = scroller.value
  if (!el) return
  const target = scrollTopForAnchor({ ...geometry.value, anchor: anchor.value })
  if (Math.abs(el.scrollTop - target) >= 0.5) {
    el.scrollTop = target
    programmatic = el.scrollTop
  }
  scrollTop.value = el.scrollTop
}

/* 行数、视口、行高变了：锚点不动，scrollTop 跟着它走。等 DOM 换上新的撑高元素再设，否则会被旧高度夹住 */
watch(
  () => [layout.value.count, viewport.value, rowHeight.value] as const,
  () => applyAnchor(anchor.value),
  { flush: 'post' },
)

let observer: ResizeObserver | null = null
onMounted(() => {
  const el = scroller.value
  if (!el) return
  viewport.value = el.clientHeight
  observer = new ResizeObserver(() => {
    viewport.value = el.clientHeight
  })
  observer.observe(el)
})
onBeforeUnmount(() => observer?.disconnect())

function rowStyle(top: number, depth: number) {
  return { '--ind': depth, height: `${rowHeight.value}px`, transform: `translateY(${top}px)` }
}

/* ── 行的显示 ───────────────────────────────────────── */

function isSelected(row: JsonNodeRow): boolean {
  return props.tree.selection.value?.key === row.key
}

function nameLabel(row: JsonNodeRow): string {
  return row.step && 'name' in row.step ? jsonNameLabel(row.step.name) : ''
}

function viewOf(row: JsonNodeRow): NodeView {
  const ok = row.entry?.state === 'ok' ? row.entry : null
  return {
    name: nameLabel(row),
    binaryName: !!row.step && 'name' in row.step && row.step.name.base64 !== null,
    preview: ok ? jsonPreview(ok.value, row.expanded) : null,
    kind: ok ? ok.value.kind : null,
    size: sizeOf(row),
  }
}

/** 元信息：对象「N 字段」、数组「N 项」、字符串字节数。展开过的容器用它的最新长度。 */
function sizeOf(row: JsonNodeRow): string | null {
  if (row.entry?.state !== 'ok') return null
  const value = row.entry.value
  const container = props.tree.containerOf(row.key)
  switch (value.kind) {
    case 'object': {
      const listing = container?.kind === 'object' ? container.listing : null
      return t.json.size.fields(listing?.status === 'listed' ? listing.names.length : value.len)
    }
    case 'array':
      return t.json.size.items(container?.kind === 'array' ? container.len : value.len)
    case 'string':
      return formatBytes(value.bytes)
    default:
      return null
  }
}

function wideText(container: ObjectContainer): string {
  const listing = container.listing
  if (listing.status === 'tooWide') return t.json.wide.summary(listing.len)
  return listing.status === 'tooLarge' ? listing.message : ''
}

function canForce(container: ObjectContainer): boolean {
  return container.listing.status === 'tooWide' && container.listing.canForce
}

function forcing(container: ObjectContainer): boolean {
  return container.listing.status === 'tooWide' && container.listing.forcing
}

function filterTotal(container: ObjectContainer): number {
  return container.listing.status === 'listed' ? container.listing.names.length : 0
}

function filterMatched(container: ObjectContainer): number {
  return container.filtered?.length ?? filterTotal(container)
}

/* ── 交互 ───────────────────────────────────────────── */

function onRowClick(row: JsonNodeRow) {
  props.tree.select(refOfRow(row))
}

function toggleRow(row: JsonNodeRow) {
  if (isExpandable(row.entry)) props.tree.toggle(refOfRow(row))
}

function retry(row: Extract<JsonAuxRow, { kind: 'listError' | 'windowError' }>) {
  if (row.kind === 'listError') props.tree.retryList(row.container)
  else props.tree.retryWindow(row.container)
}

function onFilterInput(container: ObjectContainer, event: Event) {
  props.tree.setFilter(container, (event.target as HTMLInputElement).value)
}

function reveal(index: number) {
  const next = revealAnchor({ ...geometry.value, anchor: anchor.value, index })
  if (next !== null) applyAnchor(next)
}

/* 按名称打开、点面包屑之后：等布局跟上再滚 */
watch(
  () => props.tree.revealTick.value,
  () =>
    nextTick(() => {
      const current = props.tree.selection.value
      const index = current ? layout.value.indexOf(current) : -1
      if (index >= 0) reveal(index)
    }),
)

/** 只走节点行，跳过筛选框、宽对象说明这类辅助行。 */
function step(from: number, direction: 1 | -1) {
  const count = layout.value.count
  let index = from < 0 ? (direction > 0 ? -1 : count) : from
  for (;;) {
    index += direction
    if (index < 0 || index >= count) return
    const row = layout.value.rowAt(index)
    if (row?.kind === 'node') {
      props.tree.select(refOfRow(row))
      reveal(index)
      return
    }
  }
}

/** 焦点在这些控件上时，按键归控件（筛选框里的方向键、按钮上的 Enter），不是在树上走，更不能删节点 */
const OWN_KEYS = 'input, textarea, select, button, [contenteditable]:not([contenteditable="false"])'

function onKeydown(event: KeyboardEvent) {
  if ((event.target as HTMLElement | null)?.closest(OWN_KEYS)) return
  const current = props.tree.selection.value
  const index = current ? layout.value.indexOf(current) : -1
  const row = index >= 0 ? layout.value.rowAt(index) : null
  const node = row?.kind === 'node' ? row : null
  switch (event.key) {
    case 'ArrowDown':
      event.preventDefault()
      step(index, 1)
      break
    case 'ArrowUp':
      event.preventDefault()
      step(index, -1)
      break
    case 'ArrowRight':
      if (node && isExpandable(node.entry)) {
        event.preventDefault()
        if (node.expanded) step(index, 1)
        else props.tree.expand(refOfRow(node))
      }
      break
    case 'ArrowLeft':
      if (node?.expanded) {
        event.preventDefault()
        props.tree.collapse(refOfRow(node))
      } else if (node?.parent) {
        event.preventDefault()
        props.tree.selectAndReveal(refOfContainer(node.parent))
      }
      break
    case 'Enter':
      if (node && isExpandable(node.entry)) {
        event.preventDefault()
        props.tree.toggle(refOfRow(node))
      }
      break
    // F2 修改：标量与字符串开修改值，容器就是「以文本编辑」
    case 'F2':
      if (node && !event.repeat) {
        event.preventDefault()
        if (writeActionsOf(node).edit.visible) requestWrite(node, 'edit')
        else editText(node)
      }
      break
    // 按住不放的自动重复不算：一次按键最多删一个节点
    case 'Delete':
      if (node && !event.repeat) {
        event.preventDefault()
        if (props.tree.isRemoveGuarded(refOfRow(node))) ui.notify('info', t.json.write.removeGuarded)
        else requestRemove(node)
      }
      break
    default:
      break
  }
}

/* ── 右键菜单 ───────────────────────────────────────────
   整棵树一个菜单，右键落在哪一行在捕获阶段先记下（同 Key 树的分段命中）。
   先是读（复制路径、刷新、以文本编辑），再是写（修改值、新增、插入），删除放最后、红色。 */

const ctxRow = shallowRef<JsonNodeRow | null>(null)
const ctxRef = computed<JsonNodeRef | null>(() => (ctxRow.value ? refOfRow(ctxRow.value) : null))

const ctxActions = computed(() => (ctxRow.value ? writeActionsOf(ctxRow.value) : null))

const ctxEditLabel = computed(() => {
  const inParent = ctxRow.value?.entry?.state === 'unaddressable'
  if (props.readonly) return inParent ? t.json.edit.inParentReadonly : t.json.edit.menuReadonly
  return inParent ? t.json.edit.inParent : t.json.edit.menu
})

/**
 * 这一行「以文本编辑」打开的是谁。无法按路径访问的字段打不开它自己，打开父节点的文本、定位到它的键：
 * 父节点能展开，说明它按路径访问得到，所以最近的可寻址祖先就是父节点。
 */
function editTargetOf(row: JsonNodeRow): JsonEditTarget | null {
  if (row.entry?.state === 'missing') return null
  if (row.entry?.state === 'unaddressable') {
    if (!row.parent || !row.step || !('name' in row.step)) return null
    return { ref: refOfContainer(row.parent), focusName: row.step.name }
  }
  return { ref: refOfRow(row), focusName: null }
}

function editText(row: JsonNodeRow) {
  const target = editTargetOf(row)
  if (target) emit('editText', target)
}

/* ── 写入口 ─────────────────────────────────────────────
   只读会话下一律置灰（不隐藏），原因写在 title 上；做不了的写（不是 UTF-8 的字符串、拼不成路径的名字）同样置灰写明。 */

type WriteKind = 'edit' | 'addField' | 'append' | 'insertBefore' | 'insertAfter'

function writeTitle(action: WriteAction): string | undefined {
  if (props.readonly) return t.common.readonlyConnection
  return action.blocked ?? undefined
}

function writeUsable(action: WriteAction): boolean {
  return action.visible && action.blocked === null && !props.readonly
}

function writeRequestOf(row: JsonNodeRow, kind: WriteKind): JsonWriteRequest | null {
  const ref = refOfRow(row)
  switch (kind) {
    case 'edit':
      return row.entry?.state === 'ok' ? { kind: 'edit', ref, value: row.entry.value } : null
    case 'addField':
      return { kind: 'addField', container: ref }
    case 'append':
      return { kind: 'insert', array: ref, place: { kind: 'append' } }
    default: {
      if (row.parent?.kind !== 'array' || !row.step || !('index' in row.step)) return null
      const place = kind === 'insertBefore' ? 'before' : 'after'
      return { kind: 'insert', array: refOfContainer(row.parent), place: { kind: place, index: row.step.index } }
    }
  }
}

function requestWrite(row: JsonNodeRow, kind: WriteKind) {
  const actions = writeActionsOf(row)
  const action = kind === 'insertBefore' || kind === 'insertAfter' ? actions.insert : actions[kind]
  if (!writeUsable(action)) return
  const request = writeRequestOf(row, kind)
  if (request) emit('write', request)
}

function requestRemove(row: JsonNodeRow) {
  if (writeUsable(writeActionsOf(row).remove)) emit('remove', refOfRow(row))
}

function captureRow(event: MouseEvent) {
  const target = (event.target as HTMLElement | null)?.closest<HTMLElement>('[data-row]')
  const row = target ? layout.value.rowAt(Number(target.dataset.row)) : null
  ctxRow.value = row?.kind === 'node' ? row : null
  // 右键也选中：面包屑随之指向菜单作用的那个节点
  if (ctxRef.value) props.tree.select(ctxRef.value)
}
</script>

<template>
  <CtxMenu :width="216">
    <!-- 触发区是外层包装：滚动容器要挂模板 ref，不交给 as-child 去克隆 -->
    <template #trigger>
      <div class="jtree-wrap" @contextmenu.capture="captureRow">
        <div
          ref="scroller"
          class="jtree"
          tabindex="0"
          role="tree"
          @scroll="onScroll"
          @keydown="onKeydown"
        >
          <div class="jtree-inner" :style="{ height: `${win.height}px` }">
            <template v-for="{ index, row, top, view } in visible" :key="row.id">
              <!-- 节点 -->
              <div
                v-if="row.kind === 'node' && view"
                class="trow jrow"
                :class="{ 'is-sel': isSelected(row), 'is-gone': row.entry !== undefined && row.entry.state !== 'ok' }"
                :style="rowStyle(top, row.depth)"
                :data-row="index"
                role="treeitem"
                :aria-expanded="isExpandable(row.entry) ? row.expanded : undefined"
                @click="onRowClick(row)"
                @dblclick="toggleRow(row)"
              >
                <span class="tw" @click.stop="toggleRow(row)">
                  <Icon
                    v-if="isExpandable(row.entry)"
                    :name="row.expanded ? 'chevron-down' : 'chevron-right'"
                    :size="12"
                  />
                </span>

                <!-- 名字：字段名与下标是数据（等宽），根是标注（界面字体） -->
                <span v-if="!row.step" class="jroot">{{ t.json.root }}</span>
                <span v-else-if="'index' in row.step" class="jidx">{{ row.step.index }}</span>
                <template v-else>
                  <span v-if="view.name" class="jname">{{ view.name }}</span>
                  <span v-else class="jname is-blank">{{ t.json.emptyName }}</span>
                  <span v-if="view.binaryName" class="key-bin">{{ t.common.binary }}</span>
                </template>

                <!-- 值预览 / 行状态 -->
                <span v-if="row.entry === undefined" class="jval is-pending">…</span>
                <template v-else-if="view.preview">
                  <span v-if="view.preview.tone === 'omitted'" class="jnote">{{ t.json.notFetched }}</span>
                  <span v-else class="jval" :class="{ 'is-container': view.preview.tone === 'container' }">
                    {{ view.preview.text }}
                  </span>
                  <span v-if="view.preview.tone === 'string' && view.preview.binary" class="key-bin">
                    {{ t.common.binary }}
                  </span>
                  <span class="jkind">{{ view.kind }}</span>
                  <span v-if="view.size" class="jsize">{{ view.size }}</span>
                </template>
                <span v-else-if="row.entry.state === 'missing'" class="jnote" :title="t.json.state.missingTitle">
                  {{ t.json.state.missing }}
                </span>
                <template v-else-if="row.entry.state === 'stale'">
                  <span class="jnote is-stale" :title="t.json.state.staleTitle">{{ t.json.state.stale }}</span>
                  <Btn
                    variant="ghost"
                    size="sm"
                    icon="refresh"
                    icon-only
                    :title="t.common.refresh"
                    @click.stop="tree.refreshNode(refOfRow(row))"
                  />
                </template>
                <!-- 无法按路径访问：只显示名字，值要到父节点的文本里看 -->
                <template v-else>
                  <span class="jnote" :title="t.json.state.unaddressableTitle">{{ t.json.state.unaddressable }}</span>
                  <Btn variant="ghost" size="sm" icon="file-text" @click.stop="editText(row)">
                    {{ readonly ? t.json.edit.inParentReadonly : t.json.edit.inParent }}
                  </Btn>
                </template>
              </div>

              <!-- 容器头部的辅助行：与子节点同一缩进，箭头槽留空占位 -->
              <div v-else-if="row.kind !== 'node'" class="trow jrow-aux" :style="rowStyle(top, row.depth)">
                <span class="tw" />
                <template v-if="row.kind === 'loading'">
                  <Icon name="loader" :size="12" />
                  <span class="jaux-text">{{ t.viewer.reading }}</span>
                </template>
                <template v-else-if="row.kind === 'listError' || row.kind === 'windowError'">
                  <Icon name="alert-circle" :size="12" class="jaux-err" />
                  <span class="jaux-text is-error selectable" :title="row.message">{{ row.message }}</span>
                  <Btn size="sm" variant="ghost" icon="refresh" @click.stop="retry(row)">{{ t.common.retry }}</Btn>
                </template>
                <template v-else-if="row.kind === 'wide'">
                  <Icon name="info" :size="12" />
                  <span class="jaux-text" :title="wideText(row.container)">{{ wideText(row.container) }}</span>
                  <Btn
                    v-if="canForce(row.container)"
                    size="sm"
                    :icon="forcing(row.container) ? 'loader' : 'list'"
                    :disabled="forcing(row.container)"
                    @click.stop="tree.forceList(row.container)"
                  >
                    {{ t.json.wide.forceList }}
                  </Btn>
                  <Btn size="sm" icon="search" @click.stop="tree.openByName(row.container)">
                    {{ t.json.wide.openByName }}
                  </Btn>
                </template>
                <template v-else>
                  <div class="input-wrap jfilter">
                    <span class="lead"><Icon name="filter" :size="12" /></span>
                    <input
                      class="input"
                      type="search"
                      :value="row.container.filter"
                      :placeholder="t.json.filter.placeholder(filterTotal(row.container))"
                      @input="onFilterInput(row.container, $event)"
                    />
                  </div>
                  <span v-if="row.container.filtered" class="jaux-text num">
                    {{ t.json.filter.matched(filterMatched(row.container), filterTotal(row.container)) }}
                  </span>
                </template>
              </div>
            </template>
          </div>
        </div>
      </div>
    </template>

    <!-- 节点名是数据：等宽、不大写；根是标注 -->
    <div v-if="ctxRow && ctxRow.step" class="menu-cap mono clip">
      {{ 'index' in ctxRow.step ? ctxRow.step.index : nameLabel(ctxRow) }}
    </div>
    <div v-else-if="ctxRow" class="menu-cap">{{ t.json.root }}</div>
    <MenuItem icon="copy" :disabled="!ctxRef" @select="ctxRef && tree.copyPath(ctxRef)">
      {{ t.json.copyPath }}
    </MenuItem>
    <MenuItem icon="refresh" :disabled="!ctxRef" @select="ctxRef && tree.refreshNode(ctxRef)">
      {{ t.json.refreshNode }}
    </MenuItem>
    <MenuItem icon="search" :disabled="!ctxRef" @select="ctxRef && emit('query', ctxRef)">
      {{ t.json.query.menu }}
    </MenuItem>
    <!-- 只读会话下同一个入口叫「以文本查看」，编辑器只读 -->
    <MenuItem icon="file-text" :disabled="!ctxRow || !editTargetOf(ctxRow)" @select="ctxRow && editText(ctxRow)">
      {{ ctxEditLabel }}
    </MenuItem>

    <!-- 写：只读会话下置灰，不隐藏 -->
    <template v-if="ctxRow && ctxActions">
      <template v-if="ctxActions.edit.visible || ctxActions.addField.visible || ctxActions.append.visible || ctxActions.insert.visible">
        <div class="menu-sep" />
        <MenuItem
          v-if="ctxActions.edit.visible"
          icon="pencil"
          trail="F2"
          :disabled="!writeUsable(ctxActions.edit)"
          :title="writeTitle(ctxActions.edit)"
          @select="ctxRow && requestWrite(ctxRow, 'edit')"
        >
          {{ t.json.write.menu.edit }}
        </MenuItem>
        <MenuItem
          v-if="ctxActions.addField.visible"
          icon="plus"
          :disabled="!writeUsable(ctxActions.addField)"
          :title="writeTitle(ctxActions.addField)"
          @select="ctxRow && requestWrite(ctxRow, 'addField')"
        >
          {{ t.json.write.menu.addField }}
        </MenuItem>
        <MenuItem
          v-if="ctxActions.append.visible"
          icon="plus"
          :disabled="!writeUsable(ctxActions.append)"
          :title="writeTitle(ctxActions.append)"
          @select="ctxRow && requestWrite(ctxRow, 'append')"
        >
          {{ t.json.write.menu.append }}
        </MenuItem>
        <template v-if="ctxActions.insert.visible">
          <MenuItem
            icon="arrow-up"
            :disabled="!writeUsable(ctxActions.insert)"
            :title="writeTitle(ctxActions.insert)"
            @select="ctxRow && requestWrite(ctxRow, 'insertBefore')"
          >
            {{ t.json.write.menu.insertBefore }}
          </MenuItem>
          <MenuItem
            icon="arrow-down"
            :disabled="!writeUsable(ctxActions.insert)"
            :title="writeTitle(ctxActions.insert)"
            @select="ctxRow && requestWrite(ctxRow, 'insertAfter')"
          >
            {{ t.json.write.menu.insertAfter }}
          </MenuItem>
        </template>
      </template>
      <!-- 危险项放最后、红色；删根就是删 key，走 Key 头部的删除 -->
      <template v-if="ctxActions.remove.visible">
        <div class="menu-sep" />
        <MenuItem
          icon="trash"
          danger
          trail="Del"
          :disabled="!writeUsable(ctxActions.remove)"
          :title="writeTitle(ctxActions.remove)"
          @select="ctxRow && requestRemove(ctxRow)"
        >
          {{ t.json.write.menu.remove }}
        </MenuItem>
      </template>
    </template>
  </CtxMenu>
</template>

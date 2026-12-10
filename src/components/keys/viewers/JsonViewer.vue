<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue'
import Seg from '@/components/ui/Seg.vue'
import JsonQueryView from './JsonQueryView.vue'
import JsonTextDialog from './JsonTextDialog.vue'
import JsonTextView from './JsonTextView.vue'
import JsonTreeView from './JsonTreeView.vue'
import JsonWriteDialog from './JsonWriteDialog.vue'
import { useJsonQuery } from './useJsonQuery'
import { useJsonTextDoc } from './useJsonTextDoc'
import { useJsonTree } from './useJsonTree'
import { jsonDisplayPath } from '@/api/redis'
import { formatBytes } from '@/lib/format'
import { jsonNameLabel, type JsonEditTarget, type JsonNodeRef } from '@/lib/jsonTree'
import type { JsonWriteEffect, JsonWriteRequest } from '@/lib/jsonWrite'
import type { KeyId } from '@/lib/redisKey'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import type { JsonMeta } from '@/types/ipc'

/**
 * JSON 查看器：文本、树两种视图，外加只读的 JSONPath 查询。见 doc/frontend/json-viewer.md「两种视图」「查询」。
 *
 * 各视图的状态（树的展开与选中、文本的草稿、查询的输入与结果）都在这里持有，视图第一次打开时才读或挂载，
 * 之后用 v-show 切换：来回切不重读、不丢草稿，所以切换本身不需要确认。
 */
const props = defineProps<{
  sessionId: string
  keyName: KeyId
  readonly: boolean
  /** 元信息里的 JSON 部分：默认视图与根节点的文本预检。拿不到为 null（用树） */
  meta: JsonMeta | null
}>()
const emit = defineEmits<{
  /** key 已不在或已不是 JSON（`redis.json_key_changed`）：KeyTab 重取元信息，确认后切走 */
  vanished: []
  /** 写成功：KeyTab 转正预览页、刷新元信息，不重挂 —— 重挂会把视图退回默认、把树的展开丢掉 */
  changedInPlace: []
}>()

const ui = useUiStore()
const settings = useSettingsStore()

const tree = useJsonTree({
  sessionId: props.sessionId,
  keyName: props.keyName,
  onVanished: () => emit('vanished'),
})

const textDoc = useJsonTextDoc({
  sessionId: props.sessionId,
  keyName: props.keyName,
  path: [],
  onVanished: () => emit('vanished'),
})

const query = useJsonQuery({
  sessionId: props.sessionId,
  keyName: props.keyName,
  onVanished: () => emit('vanished'),
})

/**
 * 根的文本为什么打不开：估计大小超过上限，不发 GET。估计拿不到（`memory` 为 null）时不挡，
 * 只靠取回之后的复核（`redis.json_text_too_large`）。
 */
const textBlocked = computed(() => {
  const budget = props.meta?.text
  if (!budget?.blocked || budget.memory === null) return null
  return t.json.view.textBlocked(formatBytes(budget.memory), formatBytes(budget.limit))
})

type View = 'text' | 'tree' | 'query'

/** 默认视图由元信息决定，只在打开时定一次：元信息之后刷新（写入之后）不把用户切走 */
const view = ref<View>(props.meta?.defaultView === 'text' && !textBlocked.value ? 'text' : 'tree')
const treeOpened = ref(false)
const textOpened = ref(false)
const queryOpened = ref(false)
/** 文本视图整份写回过：树上的结构已经对不上，下次切回树时重读 */
let treeStale = false

const viewOptions = computed(() => [
  {
    value: 'text',
    label: t.json.view.text,
    // 已经在文本视图里就不挡：元信息刷新后才超限的，不该把正在看的视图锁住
    disabled: textBlocked.value !== null && view.value !== 'text',
    title: textBlocked.value ?? undefined,
  },
  { value: 'tree', label: t.json.view.tree },
  { value: 'query', label: t.json.view.query },
])

const viewModel = computed({
  get: () => view.value,
  set: (value: string) => {
    view.value = value === 'text' || value === 'query' ? value : 'tree'
  },
})

/** 视图第一次打开时读；之后只在过时了才重读（文本有草稿时不重读，由文本视图如实提示） */
watch(
  view,
  (current) => {
    if (current === 'tree') {
      if (!treeOpened.value) {
        treeOpened.value = true
        void tree.load()
      } else if (treeStale) {
        treeStale = false
        void tree.load()
      }
    } else if (current === 'text') {
      textOpened.value = true
      void textDoc.ensureLoaded()
    } else {
      // 查询不预先发任何命令：用户按了执行才查
      queryOpened.value = true
    }
  },
  { immediate: true },
)

/** 树上「以此路径查询…」：切到查询视图，把这个节点的路径（文本来自后端）填进输入框，不自动执行 */
function onQueryFrom(ref: JsonNodeRef) {
  view.value = 'query'
  void query.startFrom(ref)
}

/* ── 以文本编辑 ─────────────────────────────────────── */

const editTarget = shallowRef<JsonEditTarget | null>(null)

/**
 * 树上的「以文本编辑」。根节点的文本就是文本视图，切过去（有草稿就在草稿里定位）；
 * 其余节点开对话框。根和对话框不会同时编辑同一份文本。
 */
async function onEditText(target: JsonEditTarget) {
  if (target.ref.path.length > 0) {
    editTarget.value = target
    return
  }
  const name = target.focusName
  if (textBlocked.value) {
    ui.notify('warn', name ? t.json.edit.unreachable : textBlocked.value)
    return
  }
  view.value = 'text'
  if (!name) return
  await textDoc.ensureLoaded()
  const status = textDoc.status.value
  if (status.status === 'error' && status.tooLarge) ui.notify('warn', t.json.edit.unreachable)
  else if (status.status === 'ready' && !textDoc.revealKey(name)) {
    ui.notify('warn', t.json.text.keyMissing(jsonNameLabel(name) || t.json.emptyName))
  }
}

/**
 * 子节点写成功：刷新树上的这个节点（它在父容器里的那一格与它的子树），整份文本过时，元信息刷新。
 * 关不关对话框由它自己定：编辑器里还有保存之后的改动时不关。
 */
function onSubtreeSaved(ref: JsonNodeRef) {
  ui.notify('ok', t.common.saved)
  void tree.refreshNode(ref)
  textDoc.markStale()
  query.markStale()
  emit('changedInPlace')
}

/** 整份写回成功：树过时，元信息刷新 */
function onRootSaved() {
  if (treeOpened.value) treeStale = true
  query.markStale()
  emit('changedInPlace')
}

function onVanished() {
  editTarget.value = null
  writeRequest.value = null
  emit('vanished')
}

/* ── 树上的写 ───────────────────────────────────────── */

const writeRequest = shallowRef<JsonWriteRequest | null>(null)

/** 任何一处写成功之后：整份文本过时（有草稿时由文本视图如实提示），元信息刷新、预览页转正。 */
function afterAnyWrite() {
  textDoc.markStale()
  query.markStale()
  emit('changedInPlace')
}

/** 对话框里的写成功：关掉对话框，树按结果就地更新（尽量不动展开状态与滚动位置） */
function onWritten(effect: JsonWriteEffect) {
  const kind = writeRequest.value?.kind ?? effect.kind
  writeRequest.value = null
  ui.notify('ok', t.json.write.done[kind])
  afterAnyWrite()
  void tree.afterWrite(effect)
}

/** 名字拼不成路径：关掉对话框，到这个对象的文本里去加 */
function onWriteEditText(target: JsonEditTarget) {
  writeRequest.value = null
  void onEditText(target)
}

/** 行级的删除：按设置确认（危险操作，红色）；成功后树就地拿掉它，选中落在里面的退到父节点。 */
async function onRemove(ref: JsonNodeRef) {
  // 上一次删除还没回来：不再弹确认，也不再发
  if (tree.removing.value) return
  if (settings.state.confirmDelete) {
    // 确认框里写的是后端给的路径文本（前端不拼 JSONPath）；拿不到就退回名字
    const last = ref.trail[ref.trail.length - 1]
    const fallback = last && 'name' in last ? jsonNameLabel(last.name) || t.json.emptyName : String(last && 'index' in last ? last.index : '')
    const detail = await jsonDisplayPath(ref.path).catch(() => fallback)
    const ok = await ui.confirm({
      title: t.json.write.removeTitle,
      body: t.common.deleteIrreversible,
      detail,
      confirmText: t.common.delete,
      danger: true,
    })
    if (!ok) return
  }
  if (!(await tree.removeNode(ref))) return
  ui.notify('ok', t.common.deleted)
  afterAnyWrite()
}
</script>

<template>
  <JsonTreeView
    v-if="treeOpened"
    v-show="view === 'tree'"
    :tree="tree"
    :session-id="sessionId"
    :key-name="keyName"
    :readonly="readonly"
    :text-blocked="textBlocked"
    @edit-text="onEditText"
    @write="writeRequest = $event"
    @remove="onRemove"
    @query="onQueryFrom"
  >
    <template #lead>
      <Seg v-model="viewModel" :options="viewOptions" />
    </template>
  </JsonTreeView>
  <JsonTextView
    v-if="textOpened"
    v-show="view === 'text'"
    :doc="textDoc"
    :session-id="sessionId"
    :readonly="readonly"
    @saved="onRootSaved"
    @open-tree="view = 'tree'"
  >
    <template #lead>
      <Seg v-model="viewModel" :options="viewOptions" />
    </template>
  </JsonTextView>

  <!-- 查询只读，只读会话下照常可用 -->
  <JsonQueryView v-if="queryOpened" v-show="view === 'query'" :query="query" :selection="tree.selection.value">
    <template #lead>
      <Seg v-model="viewModel" :options="viewOptions" />
    </template>
  </JsonQueryView>

  <JsonTextDialog
    v-if="editTarget"
    :key="editTarget.ref.key"
    :session-id="sessionId"
    :key-name="keyName"
    :readonly="readonly"
    :target="editTarget"
    @close="editTarget = null"
    @saved="onSubtreeSaved"
    @vanished="onVanished"
  />
  <JsonWriteDialog
    v-if="writeRequest"
    :session-id="sessionId"
    :key-name="keyName"
    :request="writeRequest"
    @close="writeRequest = null"
    @written="onWritten"
    @refresh="tree.refreshNode($event)"
    @edit-text="onWriteEditText"
    @vanished="onVanished"
  />
</template>

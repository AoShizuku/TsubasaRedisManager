<script setup lang="ts">
import { computed } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import Tip from '@/components/ui/Tip.vue'
import JsonCrumbs from './JsonCrumbs.vue'
import JsonTree from './JsonTree.vue'
import ValueDrawer from './ValueDrawer.vue'
import { childRef, drawerValueOf, jsonNameLabel, ROOT_REF, type JsonEditTarget, type JsonNodeRef } from '@/lib/jsonTree'
import { editInitialOf, type JsonWriteRequest } from '@/lib/jsonWrite'
import { keyIdBase64, type KeyId } from '@/lib/redisKey'
import { t } from '@/i18n'
import type { JsonEntry, RedisText, ValueRef } from '@/types/ipc'
import type { JsonTreeModel } from './useJsonTree'

/**
 * 树视图：面包屑与工具条、虚拟化的树、下方的值抽屉。树的状态在 `useJsonTree`（由 `JsonViewer` 持有，
 * 切到文本视图再回来，展开与选中都还在）。见 doc/frontend/json-viewer.md「树的结构」。
 */
const props = defineProps<{
  tree: JsonTreeModel
  sessionId: string
  keyName: KeyId
  readonly: boolean
  /** 「文本」视图为什么用不了（根的估计大小超限）；可用为 null。写在看得见的地方，禁用的按钮收不到悬停 */
  textBlocked: string | null
}>()
const emit = defineEmits<{
  editText: [target: JsonEditTarget]
  write: [request: JsonWriteRequest]
  remove: [ref: JsonNodeRef]
  query: [ref: JsonNodeRef]
}>()

defineSlots<{
  /** 工具条最左边：「文本 / 树」切换 */
  lead?: () => unknown
}>()

const status = computed(() => props.tree.status.value)
const selection = computed(() => props.tree.selection.value)

/** 点面包屑的第 `depth` 段：选中那个祖先，并把它滚进视口。 */
function selectCrumb(depth: number) {
  const trail = selection.value?.trail ?? []
  props.tree.selectAndReveal(trail.slice(0, depth).reduce(childRef, ROOT_REF))
}

/* ── 值抽屉 ─────────────────────────────────────────── */

const selectedEntry = computed<JsonEntry | undefined>(() =>
  selection.value ? props.tree.entryOf(selection.value) : undefined,
)

/**
 * 按值摘要的对象缓存：抽屉靠值的身份判断「换了一行」（换了就扔掉解码链与已加载的完整值），
 * 数字这类每次现做一个 `RedisText` 的话，任何一格明细到达都会让抽屉以为换了行。
 */
const drawerValues = new WeakMap<JsonEntry, RedisText | null>()

const drawerValue = computed<RedisText | null>(() => {
  const entry = selectedEntry.value
  if (entry?.state !== 'ok') return null
  if (!drawerValues.has(entry)) drawerValues.set(entry, drawerValueOf(entry.value))
  return drawerValues.get(entry) ?? null
})

/** 只有字符串有完整值可取；数字、布尔、null 随窗口取回的就是全部。 */
const drawerTarget = computed<ValueRef | null>(() => {
  const entry = selectedEntry.value
  const current = selection.value
  if (!current || entry?.state !== 'ok' || entry.value.kind !== 'string') return null
  return { kind: 'json', keyBase64: keyIdBase64(props.keyName), path: current.path }
})

const drawerTitle = computed(() => {
  const trail = selection.value?.trail
  if (!trail) return t.viewer.valueDetails
  const last = trail[trail.length - 1]
  if (!last) return t.json.drawer.root
  if ('index' in last) return t.json.drawer.item(last.index)
  return t.json.drawer.field(jsonNameLabel(last.name) || t.json.emptyName)
})

/**
 * 抽屉上的「编辑…」：当前节点是字符串时，打开修改值的对话框（同 Hash 字段的编辑，改的是值本身，不是解码出来的那一层）。
 * 不是 UTF-8 的字符串置灰写明；没随窗口取回的，对话框先加载完整值，太大就只读。
 */
const drawerEdit = computed(() => {
  const entry = selectedEntry.value
  const current = selection.value
  if (!current || entry?.state !== 'ok' || entry.value.kind !== 'string') return null
  const initial = editInitialOf(entry.value)
  const blocked = props.readonly ? t.common.readonlyConnection : initial.kind === 'blocked' ? initial.reason : null
  const request: JsonWriteRequest = { kind: 'edit', ref: current, value: entry.value }
  return { request, blocked }
})

const drawerEmptyText = computed(() => {
  if (!selection.value) return t.json.drawer.select
  const entry = selectedEntry.value
  if (!entry) return t.json.drawer.pending
  switch (entry.state) {
    case 'missing':
      return t.json.drawer.missing
    case 'stale':
      return t.json.drawer.stale
    case 'unaddressable':
      return t.json.drawer.unaddressable
    default:
      return t.json.drawer.container
  }
})
</script>

<template>
  <div class="jview">
    <!-- JSONPath 查询加在视图切换之后 -->
    <div class="toolbar jbar">
      <slot name="lead" />
      <JsonCrumbs :trail="selection?.trail ?? []" interactive @select="selectCrumb" />
      <Tip :text="t.json.copyPath">
        <Btn
          variant="ghost"
          size="sm"
          icon="copy"
          icon-only
          :disabled="!selection"
          @click="selection && tree.copyPath(selection)"
        />
      </Tip>
      <span class="spacer" />
      <Btn size="sm" icon="refresh" @click="tree.load()">{{ t.common.refresh }}</Btn>
    </div>
    <div v-if="textBlocked" class="blocked-notes is-head">
      <span>{{ t.json.view.textUnavailable(textBlocked) }}</span>
    </div>

    <div v-if="status.status === 'loading'" class="emptyline">
      <Icon name="loader" :size="16" />
      <span>{{ t.viewer.reading }}</span>
    </div>
    <div v-else-if="status.status !== 'ready'" class="emptyline">
      <Icon name="alert-circle" :size="16" />
      <span class="json-load-error selectable">
        {{ status.status === 'error' ? t.common.withDetail(t.json.loadFailed, status.message) : status.message }}
      </span>
      <Btn size="sm" icon="refresh" @click="tree.load()">{{ t.json.reload }}</Btn>
    </div>
    <JsonTree
      v-else
      :tree="tree"
      :readonly="readonly"
      @edit-text="emit('editText', $event)"
      @write="emit('write', $event)"
      @remove="emit('remove', $event)"
      @query="emit('query', $event)"
    />

    <!-- 只读显示：抽屉本来就没有保存路径。截断契约照旧（totalBytes 非空即截断，抽屉写明并给「加载完整值」） -->
    <ValueDrawer
      :title="drawerTitle"
      :value="drawerValue"
      :session-id="sessionId"
      :target="drawerTarget"
      :empty-text="drawerEmptyText"
    >
      <template v-if="drawerEdit" #actions>
        <Btn
          variant="ghost"
          size="sm"
          icon="pencil"
          :disabled="drawerEdit.blocked !== null"
          :title="drawerEdit.blocked ?? undefined"
          @click="drawerEdit && emit('write', drawerEdit.request)"
        >
          {{ t.common.edit }}
        </Btn>
      </template>
    </ValueDrawer>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import Tip from '@/components/ui/Tip.vue'
import JsonTree from './JsonTree.vue'
import ValueDrawer from './ValueDrawer.vue'
import { useJsonTree } from './useJsonTree'
import { childRef, drawerValueOf, jsonNameLabel, ROOT_REF, type JsonStep } from '@/lib/jsonTree'
import { keyIdBase64, type KeyId } from '@/lib/redisKey'
import { t } from '@/i18n'
import type { JsonEntry, RedisText, ValueRef } from '@/types/ipc'

/**
 * JSON 查看器。现在只有树视图，只读。见 doc/frontend/json-viewer.md。
 *
 * 定位符是路径段数组，JSONPath 只在后端拼：面包屑每段只显示名字或下标，「复制路径」的文本来自
 * `jsonDisplayPath`。`readonly` 先收着：写入口（行菜单、修改与新增）来了以后按它置灰。
 */
const props = defineProps<{ sessionId: string; keyName: KeyId; readonly: boolean }>()
const emit = defineEmits<{
  /** 后端说 key 已不在或已不是 JSON（`redis.json_key_changed`）：KeyTab 重取元信息，确认后切走 */
  vanished: []
}>()

const tree = useJsonTree({
  sessionId: props.sessionId,
  keyName: props.keyName,
  onVanished: () => emit('vanished'),
})

onMounted(() => void tree.load())

const status = computed(() => tree.status.value)
const selection = computed(() => tree.selection.value)

/* ── 面包屑 ─────────────────────────────────────────── */

function stepLabel(step: JsonStep): string {
  if ('index' in step) return String(step.index)
  return jsonNameLabel(step.name) || t.json.emptyName
}

/** 点面包屑的第 `depth` 段：选中那个祖先，并把它滚进视口。 */
function selectCrumb(depth: number) {
  const trail = selection.value?.trail ?? []
  tree.selectAndReveal(trail.slice(0, depth).reduce(childRef, ROOT_REF))
}

/* ── 值抽屉 ─────────────────────────────────────────── */

const selectedEntry = computed<JsonEntry | undefined>(() =>
  selection.value ? tree.entryOf(selection.value) : undefined,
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
  return 'index' in last ? t.json.drawer.item(last.index) : t.json.drawer.field(stepLabel(last))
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
  <!-- 工具条：「文本 / 树」切换与 JSONPath 查询放在面包屑左侧 -->
  <div class="toolbar jbar">
    <nav class="jcrumbs">
      <button
        class="jcrumb"
        :class="{ 'is-current': !selection?.trail.length }"
        @click="selectCrumb(0)"
      >
        <span class="clip">{{ t.json.root }}</span>
      </button>
      <template v-for="(step, depth) in selection?.trail ?? []" :key="depth">
        <Icon name="chevron-right" :size="12" />
        <!-- 名字与下标是数据：等宽。下标的方括号是 CSS 画的，不是前端拼的路径 -->
        <button
          class="jcrumb is-data"
          :class="{ 'is-index': 'index' in step, 'is-current': depth === selection!.trail.length - 1 }"
          :title="stepLabel(step)"
          @click="selectCrumb(depth + 1)"
        >
          <span class="clip">{{ stepLabel(step) }}</span>
        </button>
      </template>
    </nav>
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
  <JsonTree v-else :tree="tree" />

  <!-- 只读显示：抽屉本来就没有保存路径。截断契约照旧（totalBytes 非空即截断，抽屉写明并给「加载完整值」） -->
  <ValueDrawer
    :title="drawerTitle"
    :value="drawerValue"
    :session-id="sessionId"
    :target="drawerTarget"
    :empty-text="drawerEmptyText"
  />
</template>

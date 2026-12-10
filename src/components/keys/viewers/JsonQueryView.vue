<script setup lang="ts">
import { computed } from 'vue'
import Btn from '@/components/ui/Btn.vue'
import Icon from '@/components/ui/Icon.vue'
import Tip from '@/components/ui/Tip.vue'
import JsonTextEditor from './JsonTextEditor.vue'
import { formatBytes } from '@/lib/format'
import { utf8Length } from '@/lib/jsonText'
import type { JsonNodeRef } from '@/lib/jsonTree'
import { t } from '@/i18n'
import type { JsonQuery } from './useJsonQuery'

/**
 * 查询视图：输入 JSONPath、执行、在只读 Monaco 里看结果。查询状态在 `useJsonQuery`（由 `JsonViewer` 持有，
 * 切到别的视图再回来，输入与结果都还在）。见 doc/frontend/json-viewer.md「查询」。
 */
const props = defineProps<{
  query: JsonQuery
  /** 树上选中的节点（树还没打开过时为 null）：「用选中节点的路径」用它 */
  selection: JsonNodeRef | null
}>()

defineSlots<{
  /** 工具条最左边：视图切换 */
  lead?: () => unknown
}>()

const status = computed(() => props.query.status.value)
const result = computed(() => props.query.result.value)
const running = computed(() => status.value.status === 'running')
const resultBytes = computed(() => (result.value ? utf8Length(result.value.text) : 0))
</script>

<template>
  <div class="jview">
    <div class="toolbar">
      <slot name="lead" />
      <!-- 路径是数据：等宽。原样发送，不解析、不补全、不转义 -->
      <div class="input-wrap jquery-input">
        <span class="lead"><Icon name="search" :size="12" /></span>
        <input
          v-model="query.input.value"
          class="input mono"
          spellcheck="false"
          :placeholder="t.json.query.placeholder"
          @keydown.enter.prevent="query.run()"
        />
      </div>
      <Tip :text="t.json.query.useSelectionTitle">
        <Btn
          size="sm"
          variant="ghost"
          icon="list-tree"
          :disabled="!selection"
          @click="selection && query.startFrom(selection)"
        >
          {{ t.json.query.useSelection }}
        </Btn>
      </Tip>
      <Btn
        size="sm"
        variant="primary"
        :icon="running ? 'loader' : 'play'"
        :disabled="!query.canRun.value"
        @click="query.run()"
      >
        {{ t.json.query.run }}
      </Btn>
    </div>
    <div class="blocked-notes is-head">
      <span>{{ t.json.query.readonlyNote }}</span>
    </div>

    <div v-if="status.status === 'error'" class="banner banner-danger json-banner">
      <Icon name="alert-circle" :size="16" />
      <span class="selectable">{{ status.message }}</span>
    </div>

    <template v-if="result">
      <!-- 这份结果是哪条路径查出来的：输入框之后再改，结果仍然标着它 -->
      <div class="jquery-result">
        <span class="muted">{{ t.json.query.result }}</span>
        <span class="jquery-path selectable">{{ result.path }}</span>
        <span class="spacer" />
        <span v-if="result.binary" class="tag tag-warn">{{ t.common.binary }}</span>
        <span v-if="result.truncated" class="tag tag-warn">{{ t.viewer.truncatedTag }}</span>
        <span class="muted num">{{ formatBytes(result.truncated ? result.truncated.total : resultBytes) }}</span>
      </div>
      <div v-if="query.stale.value" class="banner banner-info json-banner">
        <Icon name="info" :size="16" />
        <span>{{ t.json.query.stale }}</span>
      </div>
      <div v-if="result.truncated" class="banner banner-warn json-banner">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ t.json.query.truncated(formatBytes(result.truncated.shown), formatBytes(result.truncated.total)) }}</span>
      </div>
      <div v-if="result.binary" class="banner banner-warn json-banner">
        <Icon name="alert-triangle" :size="16" />
        <span>{{ t.json.query.binary }}</span>
      </div>
      <JsonTextEditor :doc="query.editor" read-only />
    </template>
    <div v-else-if="status.status !== 'error'" class="emptyline">
      <Icon :name="running ? 'loader' : 'search'" :size="16" />
      <span class="jquery-hint">{{ running ? t.viewer.reading : t.json.query.hint }}</span>
    </div>
  </div>
</template>

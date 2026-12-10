<script setup lang="ts">
import Icon from '@/components/ui/Icon.vue'
import { jsonNameLabel, type JsonStep } from '@/lib/jsonTree'
import { t } from '@/i18n'

/**
 * JSON 节点的面包屑：「根」，然后每一段的名字或下标。每段只是显示，不是路径 ——
 * 路径文本只在后端拼（`jsonDisplayPath`）。树的工具条上可以点（选中那个祖先），对话框里只看。
 */
defineProps<{ trail: readonly JsonStep[]; interactive?: boolean }>()
const emit = defineEmits<{ select: [depth: number] }>()

function stepLabel(step: JsonStep): string {
  if ('index' in step) return String(step.index)
  return jsonNameLabel(step.name) || t.json.emptyName
}
</script>

<template>
  <nav class="jcrumbs">
    <component
      :is="interactive ? 'button' : 'span'"
      class="jcrumb"
      :class="{ 'is-current': !trail.length, 'is-static': !interactive }"
      @click="interactive && emit('select', 0)"
    >
      <span class="clip">{{ t.json.root }}</span>
    </component>
    <template v-for="(step, depth) in trail" :key="depth">
      <Icon name="chevron-right" :size="12" />
      <!-- 名字与下标是数据：等宽。下标的方括号是 CSS 画的，不是前端拼的路径 -->
      <component
        :is="interactive ? 'button' : 'span'"
        class="jcrumb is-data"
        :class="{ 'is-index': 'index' in step, 'is-current': depth === trail.length - 1, 'is-static': !interactive }"
        :title="stepLabel(step)"
        @click="interactive && emit('select', depth + 1)"
      >
        <span class="clip">{{ stepLabel(step) }}</span>
      </component>
    </template>
  </nav>
</template>

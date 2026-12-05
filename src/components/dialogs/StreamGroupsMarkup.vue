<script setup lang="ts">
import { computed } from 'vue'
import { markupParts } from '@/lib/streamGroups'

/**
 * 渲染词典里带标记的整句：`{b}…{/b}` 加粗、`{code}…{/code}` 等宽、`{input}` 处放 `input` 插槽
 * （输入框夹在句子中间时）。句子仍是词典里的一个条目，语序与标点由词典决定，见 `markupParts`。
 *
 * 消费组页与它的对话框共用。根节点是片段：放进 flex 容器（`.pop-opt`）时文本段与输入框各是一个 flex 项。
 */
const props = defineProps<{
  text: string
  /** 等宽段的类名：消费组页用 `sg-data`，对话框用 `mono` */
  codeClass?: string
  boldClass?: string
}>()
defineSlots<{ input?: () => unknown }>()

const parts = computed(() => markupParts(props.text))
</script>

<template>
  <template v-for="(part, index) in parts" :key="index">
    <b v-if="part.kind === 'b'" :class="boldClass">{{ part.text }}</b>
    <span v-else-if="part.kind === 'code'" :class="codeClass ?? 'mono'">{{ part.text }}</span>
    <slot v-else-if="part.kind === 'input'" name="input" />
    <template v-else>{{ part.text }}</template>
  </template>
</template>

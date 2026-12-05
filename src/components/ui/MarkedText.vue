<script setup lang="ts">
import { computed } from 'vue'
import { markedParts } from '@/i18n/marks'

/**
 * 把词典里带句内标记的整句渲染成行内文本（标记见 `src/i18n/marks.ts`）：`{b}…{/b}` 成 `<b>`，
 * `{code}…{/code}` 成 `<code>`（`code-tag="span"` 时成 `<span>`），`{input}` 处放 `input` 插槽 ——
 * 输入框夹在句子中间时用。
 *
 * 句子在词典里是一个条目，渲染时才按标记切开 —— 切成几个条目再拼，英文语序就对不上
 * （doc/frontend/i18n.md「词典」）。各段一律走插值，不用 v-html。
 * 模板里标签之间不留空白：空格只能来自文案本身。
 *
 * 根节点是片段：放进 flex 容器（`.pop-opt`）时文本段与输入框各是一个 flex 项。
 */
const props = withDefaults(
  defineProps<{
    text: string
    /** 加粗段的类名，如 `num` */
    boldClass?: string
    /** 等宽段的类名：消费组页用 `sg-data`，对话框用 `mono` */
    codeClass?: string
    /** 等宽段的标签。默认 `<code>`；配 `mono` / `sg-data` 类名的地方用 `<span>` */
    codeTag?: 'code' | 'span'
  }>(),
  { codeTag: 'code' },
)
defineSlots<{ input?: () => unknown }>()

const parts = computed(() => markedParts(props.text))
/* 没给类名就不出 class 属性：`:class` 绑 undefined 会留下一个空的 `class=""` */
const boldAttrs = computed(() => (props.boldClass ? { class: props.boldClass } : {}))
const codeAttrs = computed(() => (props.codeClass ? { class: props.codeClass } : {}))
</script>

<template>
  <template v-for="(part, index) in parts" :key="index"
    ><b v-if="part.kind === 'b'" v-bind="boldAttrs">{{ part.text }}</b
    ><component :is="codeTag" v-else-if="part.kind === 'code'" v-bind="codeAttrs">{{ part.text }}</component
    ><slot v-else-if="part.kind === 'input'" name="input"
    /><template v-else>{{ part.text }}</template></template
  >
</template>

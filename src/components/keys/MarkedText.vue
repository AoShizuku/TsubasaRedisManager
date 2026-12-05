<script setup lang="ts">
import { computed } from 'vue'

/**
 * 把词典里带标记的整句渲染成行内文本：`{b}…{/b}` 加粗，`{code}…{/code}` 成 `<code>`。
 *
 * 句子在词典里是一个条目，渲染时才按标记切开 —— 切成几个条目再拼，英文语序就对不上
 * （doc/frontend/i18n.md「词典」）。标记不嵌套；各段一律走插值，不用 v-html。
 * 模板里标签之间不留空白：空格只能来自文案本身。
 */
const props = defineProps<{ text: string }>()

interface Segment {
  text: string
  mark: 'b' | 'code' | null
}

const segments = computed<Segment[]>(() => {
  const marks = /\{(b|code)\}([\s\S]*?)\{\/\1\}/g
  const source = props.text
  const out: Segment[] = []
  let last = 0
  for (let match = marks.exec(source); match; match = marks.exec(source)) {
    if (match.index > last) out.push({ text: source.slice(last, match.index), mark: null })
    out.push({ text: match[2], mark: match[1] === 'b' ? 'b' : 'code' })
    last = match.index + match[0].length
  }
  if (last < source.length) out.push({ text: source.slice(last), mark: null })
  return out
})
</script>

<template>
  <template v-for="(segment, index) in segments" :key="index"
    ><b v-if="segment.mark === 'b'">{{ segment.text }}</b
    ><code v-else-if="segment.mark === 'code'">{{ segment.text }}</code
    ><template v-else>{{ segment.text }}</template></template
  >
</template>

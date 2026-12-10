<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import Icon from '@/components/ui/Icon.vue'
import type { EditorHandle } from '@/lib/monaco'
import { loadMonaco } from '@/lib/monacoLoader'
import { useSettingsStore } from '@/stores/settings'
import { t } from '@/i18n'
import type { JsonEditorSource } from './useJsonTextDoc'

/**
 * JSON 文本的 Monaco 编辑器（文本视图、「以文本编辑」、查询结果共用）。内容、草稿、保存都在 `useJsonTextDoc`；这里只管编辑器本身，
 * 按 doc 的计数器整份换内容、选中一段、标错误、格式化。
 *
 * Monaco 按需动态加载（`lib/monacoLoader.ts`），加载期间用静态回退视图先把文本摆出来，同 `StringViewer`。
 */
const props = defineProps<{ doc: JsonEditorSource; readOnly: boolean }>()

const settings = useSettingsStore()

const host = ref<HTMLElement | null>(null)
const editor = shallowRef<EditorHandle | null>(null)
let disposed = false

/* 回退视图不虚拟化，只画前面这些行：它只活到编辑器就绪为止 */
const FALLBACK_LINES = 400

const fallback = computed(() => {
  const lines = props.doc.text.value.split('\n')
  const shown = lines.slice(0, FALLBACK_LINES)
  return {
    gutter: shown.map((_, index) => index + 1).join('\n'),
    code: shown.join('\n'),
    rest: lines.length - shown.length,
  }
})

function applyFocus(handle: EditorHandle) {
  const range = props.doc.focusRange.value
  if (!range) return
  handle.select({
    startLine: range.start.line,
    startColumn: range.start.column,
    endLine: range.end.line,
    endColumn: range.end.column,
  })
}

function applyProblem(handle: EditorHandle) {
  const problem = props.doc.problem.value
  handle.setMarker(problem?.position ? { ...problem.position, message: problem.marker } : null)
}

async function mountEditor() {
  if (!host.value) return
  const { createEditor } = await loadMonaco()
  // 动态 import 期间组件可能已经卸载：再 create 会把编辑器连同 worker 一起漏掉
  if (disposed || !host.value) return
  const handle = createEditor(host.value, {
    value: props.doc.text.value,
    language: 'json',
    readOnly: props.readOnly,
    wordWrap: settings.state.editorWordWrap,
    tabSize: settings.state.editorTabSize,
    minimap: settings.state.editorMinimap,
  })
  handle.onChange(() => {
    props.doc.text.value = handle.getValue()
  })
  editor.value = handle
  // 编辑器就绪之前请求过的定位、标过的错误，补上
  applyFocus(handle)
  applyProblem(handle)
  /* 等一帧再撤掉回退视图：`setValue` 的渲染排在 Monaco 自己的下一帧，此刻撤会露出一帧空编辑器 */
  requestAnimationFrame(() => {
    if (!disposed) props.doc.editorReady.value = true
  })
}

onMounted(() => void mountEditor())

onBeforeUnmount(() => {
  disposed = true
  props.doc.editorReady.value = false
  editor.value?.dispose()
})

/* 读取完成：整份换内容。setValue 会触发 onChange，text 写回的是同一份 */
watch(
  () => props.doc.contentTick.value,
  () => {
    editor.value?.setValue(props.doc.text.value)
    editor.value?.setMarker(null)
  },
)

watch(
  () => props.readOnly,
  (readOnly) => editor.value?.updateOptions({ readOnly }),
)

watch(
  () => props.doc.focusTick.value,
  () => editor.value && applyFocus(editor.value),
)

watch(
  () => props.doc.problem.value,
  () => editor.value && applyProblem(editor.value),
)

watch(
  () => props.doc.formatTick.value,
  () => void editor.value?.format(),
)

watch(
  () => [settings.state.editorWordWrap, settings.state.editorMinimap] as const,
  ([wrap, minimap]) => editor.value?.updateOptions({ wordWrap: wrap ? 'on' : 'off', minimap: { enabled: minimap } }),
)
</script>

<template>
  <div class="editor">
    <div ref="host" class="monaco-host" />
    <div v-if="!doc.editorReady.value" class="ed-overlay">
      <div v-if="doc.status.value.status !== 'ready'" class="emptyline">
        <Icon name="loader" :size="16" />
        <span>{{ t.viewer.reading }}</span>
      </div>
      <template v-else>
        <div class="ed-fallback">
          <div class="ed-gutter num">{{ fallback.gutter }}</div>
          <div class="ed-code">{{ fallback.code }}</div>
        </div>
        <div v-if="fallback.rest > 0" class="ed-more num">{{ t.viewer.string.moreLines(fallback.rest) }}</div>
      </template>
    </div>
  </div>
</template>

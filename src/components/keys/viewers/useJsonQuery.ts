import { computed, onScopeDispose, ref, shallowRef } from 'vue'
import { toFault } from '@/api/invoke'
import { jsonDisplayPath, queryJson } from '@/api/redis'
import { presentJsonText, type JsonTextPresentation, type TextPosition } from '@/lib/jsonText'
import type { JsonNodeRef } from '@/lib/jsonTree'
import type { KeyId } from '@/lib/redisKey'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import { JSON_KEY_CHANGED } from './useJsonTree'
import type { JsonEditorSource, JsonTextProblem, JsonTextStatus } from './useJsonTextDoc'

export type JsonQueryStatus =
  | { status: 'idle' }
  | { status: 'running' }
  | { status: 'done' }
  | { status: 'error'; message: string }

/** 一次查询的结果：执行的是哪条路径、怎么显示。 */
export interface JsonQueryResult extends JsonTextPresentation {
  /** 执行时输入框里的原文（之后输入框再改，结果仍标着它） */
  path: string
}

export interface JsonQueryOptions {
  sessionId: string
  keyName: KeyId
  onVanished: () => void
}

/**
 * JSONPath 查询（只读）。见 doc/frontend/json-viewer.md「查询」。
 *
 * - 输入框里的路径**原样**发 `JSON.GET key <path>`：前端不解析、不补全、不转义——程序拼的路径一律来自后端，
 *   用户输的原样，同 `escapeGlob` 的规则。
 * - RedisJSON 不返回每个匹配项的路径，结果对不回树上的节点，所以只读；它是一份展示用的文本，超过上限就截断。
 * - 结果交给只读的 `JsonTextEditor`：这里给它要的那几样（`editor`），定位、标错、格式化的计数器从不变。
 */
export function useJsonQuery(options: JsonQueryOptions) {
  const { sessionId, keyName } = options
  const settings = useSettingsStore()
  const ui = useUiStore()

  /** 输入框里的路径 */
  const input = ref('')
  const status = shallowRef<JsonQueryStatus>({ status: 'idle' })
  const result = shallowRef<JsonQueryResult | null>(null)
  /** 结果是在文档改动之前查的（树上写过、整份写回过）：如实说一句，重新执行就是最新的 */
  const stale = ref(false)

  /* 只读编辑器的数据源 */
  const editor: JsonEditorSource = {
    text: ref(''),
    status: shallowRef<JsonTextStatus>({ status: 'idle' }),
    contentTick: ref(0),
    focusTick: ref(0),
    focusRange: shallowRef<{ start: TextPosition; end: TextPosition } | null>(null),
    problem: shallowRef<JsonTextProblem | null>(null),
    formatTick: ref(0),
    editorReady: ref(false),
  }

  /** 空白的路径不发：那不是一条路径。发出去的是输入框里的原文，不修剪 */
  const canRun = computed(() => input.value.trim() !== '' && status.value.status !== 'running')

  /** 查询的代数：先发的后到就丢掉 */
  let seq = 0
  let disposed = false
  onScopeDispose(() => {
    disposed = true
    seq += 1
  })

  async function run(): Promise<void> {
    if (input.value.trim() === '') return
    const path = input.value
    const mine = (seq += 1)
    status.value = { status: 'running' }
    try {
      const raw = await queryJson(sessionId, keyName, path)
      if (mine !== seq) return
      const shown = presentJsonText(raw, settings.state.formatJsonOnOpen)
      result.value = { ...shown, path }
      stale.value = false
      editor.text.value = shown.text
      editor.status.value = { status: 'ready' }
      editor.contentTick.value += 1
      status.value = { status: 'done' }
    } catch (error) {
      if (mine !== seq) return
      const fault = toFault(error)
      // 语法错误等是 command_failed，detail 是服务端原文，照写
      status.value = { status: 'error', message: t.common.withDetail(t.json.query.failed, fault.text) }
      if (fault.code === JSON_KEY_CHANGED) options.onVanished()
    }
  }

  /**
   * 用一个节点的路径作为起点：文本来自后端（`jsonDisplayPath`），前端不拼。填进输入框后用户可以随意改，
   * 不自动执行。
   */
  async function startFrom(ref: JsonNodeRef): Promise<void> {
    try {
      const text = await jsonDisplayPath(ref.path)
      if (!disposed) input.value = text
    } catch (error) {
      ui.notifyError(error, t.json.query.pathFailed)
    }
  }

  function markStale() {
    if (result.value) stale.value = true
  }

  return { input, status, result, stale, editor, canRun, run, startFrom, markStale }
}

export type JsonQuery = ReturnType<typeof useJsonQuery>

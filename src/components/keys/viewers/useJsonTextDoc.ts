import { computed, onScopeDispose, ref, shallowRef } from 'vue'
import { toFault, type AppFault } from '@/api/invoke'
import { getJsonText, getJsonTextBudget, setJsonValue } from '@/api/redis'
import { locateTopLevelKey, lossyText, positionAt, positionFromByteColumn, type TextPosition } from '@/lib/jsonText'
import { prettyJson } from '@/lib/redisValue'
import { base64FromText, bytesOf, isBinaryText } from '@/lib/redisText'
import type { KeyId } from '@/lib/redisKey'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'
import type { JsonSegment, RedisText } from '@/types/ipc'
import { JSON_KEY_CHANGED } from './useJsonTree'

const JSON_TEXT_TOO_LARGE = 'redis.json_text_too_large'
const JSON_INVALID = 'redis.json_invalid'

export type JsonTextStatus =
  | { status: 'idle' }
  /** 预检中（`getJsonTextBudget`） */
  | { status: 'checking' }
  | { status: 'loading' }
  | { status: 'ready' }
  /** 预检说估计大小超过上限：没有发 GET */
  | { status: 'blocked'; memory: number; limit: number }
  /** 读取失败。`tooLarge`：取回后按文本字节复核超限（`redis.json_text_too_large`） */
  | { status: 'error'; message: string; tooLarge: boolean }

/** 保存失败的原因；`position` 是编辑器里出错的位置（`redis.json_invalid` 带行列时才有） */
export interface JsonTextProblem {
  message: string
  /** 标在编辑器上的那一句：不带「保存失败」前缀 */
  marker: string
  position: TextPosition | null
  /**
   * 保存时 key 已不在或已不是 JSON（`redis.json_key_changed`）。这时**先不发 `vanished`**：
   * 发了查看器就卸载，草稿连复制的机会都没有。界面给「复制草稿」与「重新检查 Key」（`confirmVanished`）。
   */
  keyGone: boolean
}

export interface JsonTextDocOptions {
  sessionId: string
  keyName: KeyId
  /** 这份文本是哪个节点的；`[]` 是根（文本视图） */
  path: JsonSegment[]
  onVanished: () => void
}

/**
 * 一个节点的 JSON 文本：读、排版、草稿、保存。文本视图（根）与「以文本编辑」（子树）共用，
 * 编辑器本身在 `JsonTextEditor.vue`，两边靠这里的几个计数器对话（整份换内容、选中一段、格式化）。
 * 见 doc/frontend/json-viewer.md「文本视图」。
 *
 * - 读：`getJsonText` 回服务端的紧凑原文，按「打开时格式化」设置用 `prettyJson` 排版 —— 只动空白，
 *   **不做 `JSON.parse` 往返**，大整数、`1.0`、`-0.0`、键的写法都原样。
 * - 写：编辑器里的文本按 UTF-8 编成 base64 原样交给后端，后端校验后原样发送，也不重新序列化。
 * - 原文含非 UTF-8 的字符串时按 UTF-8 显示（非法字节成了 U+FFFD），只读：照着保存会把它们改掉。
 */
export function useJsonTextDoc(options: JsonTextDocOptions) {
  const { sessionId, keyName, path } = options
  const settings = useSettingsStore()
  const ui = useUiStore()

  const status = shallowRef<JsonTextStatus>({ status: 'idle' })
  /** 编辑器里此刻的内容 */
  const text = ref('')
  /** 读回来（排过版）的内容，或最近一次保存成功时发出去的内容：和它不同就是有未保存的改动 */
  const base = ref('')
  const binary = ref(false)
  /** 别处（树上的「以文本编辑」）改过这份文档：没有草稿就重读，有草稿就如实说 */
  const stale = ref(false)
  const saving = ref(false)
  const problem = shallowRef<JsonTextProblem | null>(null)
  const editorReady = ref(false)

  /** 递增 = 内容整个换了（读取完成），编辑器要 setValue */
  const contentTick = ref(0)
  /** 递增 = 请编辑器选中 `focusRange` */
  const focusTick = ref(0)
  const focusRange = shallowRef<{ start: TextPosition; end: TextPosition } | null>(null)
  /** 递增 = 请编辑器用 Monaco 自带的格式化器排版（同样只动空白） */
  const formatTick = ref(0)

  const dirty = computed(() => status.value.status === 'ready' && text.value !== base.value)
  /**
   * 正在保存或正在读：编辑器只读，格式化与保存置灰。保存期间的输入、格式化不该在之后被读回冲掉，
   * 读取期间的输入不该被读回来的内容盖掉 —— 干脆不让它们发生。
   */
  const busy = computed(() => saving.value || status.value.status !== 'ready')

  /** 读取的代数：后发的读取回来之前，先发的那次回来要丢掉 */
  let seq = 0
  let pending: Promise<void> | null = null
  let disposed = false
  onScopeDispose(() => {
    disposed = true
    seq += 1
  })

  function fail(error: unknown) {
    const fault = toFault(error)
    status.value = { status: 'error', message: fault.text, tooLarge: fault.code === JSON_TEXT_TOO_LARGE }
    if (fault.code === JSON_KEY_CHANGED) options.onVanished()
  }

  async function run(preflight: boolean, mine: number) {
    problem.value = null
    if (preflight) {
      status.value = { status: 'checking' }
      try {
        const budget = await getJsonTextBudget(sessionId, keyName, path)
        if (mine !== seq) return
        // 估计值只用来不白搬一次大文档；拿不到（null）时只靠取回之后的复核
        if (budget.blocked && budget.memory !== null) {
          status.value = { status: 'blocked', memory: budget.memory, limit: budget.limit }
          return
        }
      } catch (error) {
        if (mine === seq) fail(error)
        return
      }
    }
    status.value = { status: 'loading' }
    try {
      const raw = await getJsonText(sessionId, keyName, path)
      if (mine !== seq) return
      binary.value = isBinaryText(raw)
      const shown = lossyText(raw)
      const display = settings.state.formatJsonOnOpen ? (prettyJson(shown) ?? shown) : shown
      text.value = display
      base.value = display
      stale.value = false
      status.value = { status: 'ready' }
      contentTick.value += 1
    } catch (error) {
      if (mine === seq) fail(error)
    }
  }

  /** 读取。`preflight`：先问估计大小，超限就不发 GET（子树走这条；根的预检在元信息里）。 */
  function open(preflight = false): Promise<void> {
    const mine = (seq += 1)
    const task = run(preflight, mine).finally(() => {
      if (pending === task) pending = null
    })
    pending = task
    return task
  }

  /** 还没读过、或过时了又没有草稿：读一次。正在读就等它。 */
  function ensureLoaded(): Promise<void> {
    if (pending) return pending
    const current = status.value.status
    if (current === 'idle' || (stale.value && !dirty.value)) return open()
    return Promise.resolve()
  }

  function problemOf(fault: AppFault, submitted: string): JsonTextProblem {
    let position: TextPosition | null = null
    const { line, column } = fault.args
    if (fault.code === JSON_INVALID && typeof line === 'number' && typeof column === 'number') {
      position = positionFromByteColumn(submitted, line, column)
    }
    return {
      message: t.common.withDetail(t.common.saveFailed, fault.text),
      marker: fault.message,
      position,
      keyGone: fault.code === JSON_KEY_CHANGED,
    }
  }

  /**
   * 保存编辑器里的文本。成功返回 true（之后用 `settleAfterSave` 决定读不读回）；失败把原因放进 `problem`，
   * 不弹通知 —— 原因要留在编辑器旁边，`redis.json_invalid` 还要标到出错的位置上。
   * `redis.json_key_changed` 在这里也不发 `vanished`，见 `JsonTextProblem.keyGone`。
   */
  async function save(): Promise<boolean> {
    if (saving.value || status.value.status !== 'ready') return false
    const submitted = text.value
    saving.value = true
    problem.value = null
    try {
      await setJsonValue(sessionId, keyName, path, { kind: 'json', base64: base64FromText(submitted) })
      if (!disposed) base.value = submitted
      return true
    } catch (error) {
      if (!disposed) problem.value = problemOf(toFault(error), submitted)
      return false
    } finally {
      saving.value = false
    }
  }

  /**
   * 把光标放到根对象某个字段的键上（无法按路径访问的字段，在父节点的文本里定位它）。
   * 找的是编辑器里此刻的文本：有草稿时就在草稿里找。找不到返回 false。
   */
  function revealKey(name: RedisText): boolean {
    const range = locateTopLevelKey(text.value, bytesOf(name))
    if (!range) return false
    focusRange.value = { start: positionAt(text.value, range.start), end: positionAt(text.value, range.end) }
    focusTick.value += 1
    return true
  }

  /**
   * 保存成功之后：没有新的改动就读回服务端此刻存的样子（存进去的未必还是你写的那份文本）；
   * 有（保存期间又改了）就不读回 —— 读回会把它们冲掉 —— 只标成过时。
   */
  async function settleAfterSave(): Promise<void> {
    if (dirty.value) markStale()
    else await open()
  }

  function markStale() {
    stale.value = true
  }

  /** 保存时发现 key 已不在：用户看过、复制过草稿之后，交给 KeyTab 重取元信息。 */
  function confirmVanished() {
    options.onVanished()
  }

  async function copyDraft() {
    try {
      await navigator.clipboard.writeText(text.value)
      ui.notify('ok', t.json.text.draftCopied)
    } catch (error) {
      ui.notifyError(error, t.common.copyFailed)
    }
  }

  function requestFormat() {
    formatTick.value += 1
  }

  return {
    status,
    text,
    binary,
    stale,
    saving,
    problem,
    dirty,
    busy,
    editorReady,
    contentTick,
    focusTick,
    focusRange,
    formatTick,
    open,
    ensureLoaded,
    save,
    settleAfterSave,
    revealKey,
    markStale,
    confirmVanished,
    copyDraft,
    requestFormat,
  }
}

export type JsonTextDoc = ReturnType<typeof useJsonTextDoc>

/**
 * `JsonTextEditor` 要的那一部分：内容、状态与几个计数器。文本视图、「以文本编辑」给的是整个 `JsonTextDoc`，
 * 查询结果只给这几样（它只读，不定位、不标错、不格式化，对应的计数器从不变）。
 */
export type JsonEditorSource = Pick<
  JsonTextDoc,
  'text' | 'status' | 'contentTick' | 'focusTick' | 'focusRange' | 'problem' | 'formatTick' | 'editorReady'
>

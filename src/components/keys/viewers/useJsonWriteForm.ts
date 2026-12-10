import { computed, onScopeDispose, ref, shallowRef } from 'vue'
import { toFault } from '@/api/invoke'
import { addJsonField, getFullValue, insertJsonArrayItem, setJsonValue } from '@/api/redis'
import { formatBytes } from '@/lib/format'
import { positionFromByteColumn, type TextPosition } from '@/lib/jsonText'
import {
  classifyWriteFault,
  editInitialOf,
  inputOf,
  insertIndexOf,
  stringInitial,
  type JsonValueMode,
  type JsonWriteEffect,
  type JsonWriteRequest,
  type WriteFaultKind,
} from '@/lib/jsonWrite'
import { keyIdBase64, type KeyId } from '@/lib/redisKey'
import { base64FromText, isBinaryText, isTruncated, textValue } from '@/lib/redisText'
import { useUiStore } from '@/stores/ui'
import { t } from '@/i18n'

/** 写失败的原因，留在对话框里；`position` 是值输入框里出错的位置（`redis.json_invalid` 带行列时才有） */
export interface JsonWriteProblem {
  kind: WriteFaultKind
  message: string
  position: TextPosition | null
}

export interface JsonWriteFormOptions {
  sessionId: string
  keyName: KeyId
  request: JsonWriteRequest
}

/**
 * 「修改值 / 新增字段 / 插入元素」对话框的表单：输入、提交、失败分流。树怎么跟着变由调用方拿着返回的
 * `JsonWriteEffect` 去做（`useJsonTree.afterWrite`）。见 doc/frontend/json-viewer.md「写」。
 *
 * **值的输入不做 `JSON.parse` 往返**：JSON 写法的文本按 UTF-8 原样交给后端，后端校验（单个 JSON 值、没有重复键）
 * 后原样发送；数字、键的写法都不会被前端改写。字符串写法交给后端编码成字符串字面量。
 */
export function useJsonWriteForm(options: JsonWriteFormOptions) {
  const { sessionId, keyName, request } = options
  const ui = useUiStore()

  const mode = ref<JsonValueMode>('json')
  const text = ref('')
  /** 新增字段的名字（文本）。首尾空白、服务端认不了的名字由后端判 */
  const name = ref('')
  /** 修改的字符串没随窗口取回，正在加载完整值 */
  const loading = ref(false)
  /** 改不了的原因（不是 UTF-8、太大）；非空时输入只读、提交置灰 */
  const blocked = ref<string | null>(null)
  const submitting = ref(false)
  const problem = shallowRef<JsonWriteProblem | null>(null)
  /** 字符串写法用不了的原因（要改的字符串里有回车符）；非空时只能用 JSON 写法 */
  const stringBlocked = ref<string | null>(null)
  /** 字符串写法下粘贴了带回车符的内容：文本框已经把它们换成了换行，要说出来 */
  const crPasted = ref(false)

  let disposed = false
  onScopeDispose(() => {
    disposed = true
  })

  /** JSON 写法不能空着交（那不是一个值）；字符串写法可以是空串 */
  const canSubmit = computed(
    () =>
      !submitting.value &&
      !loading.value &&
      blocked.value === null &&
      (mode.value === 'string' || text.value.trim() !== ''),
  )

  /** 修改值：按当前的值预填；字符串没随窗口取回就先加载完整值。 */
  async function prepare(): Promise<void> {
    if (request.kind !== 'edit') return
    const initial = editInitialOf(request.value)
    if (initial.kind === 'blocked') {
      blocked.value = initial.reason
      return
    }
    if (initial.kind === 'text') {
      mode.value = initial.mode
      text.value = initial.text
      stringBlocked.value = initial.stringBlocked
      return
    }
    mode.value = 'string'
    loading.value = true
    try {
      const full = await getFullValue(sessionId, { kind: 'json', keyBase64: keyIdBase64(keyName), path: request.ref.path })
      if (disposed) return
      // 截断的值改了再写回就是丢掉后面那段（截断契约）
      if (isTruncated(full)) blocked.value = t.json.write.tooLongToEdit(formatBytes(full.totalBytes ?? 0))
      else if (isBinaryText(full)) blocked.value = t.json.write.binaryString
      else {
        const loaded = stringInitial(full.text ?? '')
        if (loaded.kind === 'text') {
          mode.value = loaded.mode
          text.value = loaded.text
          stringBlocked.value = loaded.stringBlocked
        }
      }
    } catch (error) {
      if (disposed) return
      const fault = toFault(error)
      // 原因写在 problem 里（key 没了时还要给「重新检查 Key」）；blocked 只用来锁住输入，不再重复一遍
      blocked.value = ''
      problem.value = { kind: classifyWriteFault(fault.code), message: fault.text, position: null }
    } finally {
      loading.value = false
    }
  }

  async function send(): Promise<JsonWriteEffect> {
    const input = inputOf(mode.value, text.value)
    switch (request.kind) {
      case 'edit':
        await setJsonValue(sessionId, keyName, request.ref.path, input)
        return { kind: 'edit', ref: request.ref }
      case 'addField':
        await addJsonField(sessionId, keyName, request.container.path, base64FromText(name.value), input)
        return { kind: 'addField', container: request.container, name: textValue(name.value) }
      case 'insert': {
        const index = insertIndexOf(request.place)
        await insertJsonArrayItem(sessionId, keyName, request.array.path, index, input)
        return { kind: 'insert', array: request.array, index }
      }
    }
  }

  /**
   * 提交。成功返回树要做的变化；失败把原因放进 `problem`（输入都留着），返回 null。
   * `redis.json_key_changed` 在这里不发 `vanished`：对话框先让用户复制输入，再交给 KeyTab（同文本视图的口径）。
   */
  async function submit(): Promise<JsonWriteEffect | null> {
    if (!canSubmit.value) return null
    const submitted = text.value
    submitting.value = true
    problem.value = null
    try {
      return await send()
    } catch (error) {
      const fault = toFault(error)
      const kind = classifyWriteFault(fault.code)
      let position: TextPosition | null = null
      const { line, column } = fault.args
      if (kind === 'invalid' && typeof line === 'number' && typeof column === 'number') {
        position = positionFromByteColumn(submitted, line, column)
      }
      if (!disposed) problem.value = { kind, message: fault.text, position }
      return null
    } finally {
      submitting.value = false
    }
  }

  /** 切换写法；字符串写法用不了时不切 */
  function setMode(next: JsonValueMode) {
    if (next === 'string' && stringBlocked.value) return
    mode.value = next
    if (next !== 'string') crPasted.value = false
  }

  /** 文本框收到粘贴：字符串写法下粘贴的内容里有回车符，文本框会把它换成换行，记下来告诉用户 */
  function notePaste(pasted: string) {
    if (mode.value === 'string' && pasted.includes('\r')) crPasted.value = true
  }

  /** key 没了、写不进去时，先把输入拿走 */
  async function copyInput() {
    try {
      await navigator.clipboard.writeText(text.value)
      ui.notify('ok', t.json.write.inputCopied)
    } catch (error) {
      ui.notifyError(error, t.common.copyFailed)
    }
  }

  return {
    mode,
    text,
    name,
    loading,
    blocked,
    submitting,
    problem,
    stringBlocked,
    crPasted,
    canSubmit,
    prepare,
    submit,
    setMode,
    notePaste,
    copyInput,
  }
}

export type JsonWriteForm = ReturnType<typeof useJsonWriteForm>

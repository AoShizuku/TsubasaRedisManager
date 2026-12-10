import { t } from '@/i18n'
import { refOfTrail, type JsonNodeRef, type JsonNodeRow } from './jsonTree'
import { base64FromText, isBinaryText } from './redisText'
import type { JsonInput, JsonValue, RedisText } from '@/types/ipc'

/**
 * 树上的写：请求与结果的形状、一个节点上能做哪些写、错误怎么分流。纯逻辑，IPC 在 `useJsonWriteForm` 与 `useJsonTree`。
 * 见 doc/frontend/json-viewer.md「写」。
 */

/**
 * 值的两种写法。`json`：用户写的 JSON 文本，**原样**交给后端（后端校验，不重新序列化，前端也不 `JSON.parse`）；
 * `string`：直接输入字符串的内容，后端编码成 JSON 字符串字面量，不用自己加引号与转义。
 */
export type JsonValueMode = 'json' | 'string'

export function inputOf(mode: JsonValueMode, text: string): JsonInput {
  return { kind: mode, base64: base64FromText(text) }
}

/** 数组的插入位置：某一项之前、之后，或追加到末尾。 */
export type InsertPlace = { kind: 'before'; index: number } | { kind: 'after'; index: number } | { kind: 'append' }

/** 插入位置 → 后端的下标（新元素插在这个下标之前，`0 ≤ index ≤ len`）；追加是 null（`ARRAPPEND`）。 */
export function insertIndexOf(place: InsertPlace): number | null {
  switch (place.kind) {
    case 'before':
      return place.index
    case 'after':
      return place.index + 1
    default:
      return null
  }
}

/** 对话框打开的是哪一种写。 */
export type JsonWriteRequest =
  /** 修改一个标量或字符串的值；`value` 是打开时的值摘要，用来预填 */
  | { kind: 'edit'; ref: JsonNodeRef; value: JsonValue }
  | { kind: 'addField'; container: JsonNodeRef }
  | { kind: 'insert'; array: JsonNodeRef; place: InsertPlace }

/** 写成功之后树要怎么跟着变。 */
export type JsonWriteEffect =
  | { kind: 'edit'; ref: JsonNodeRef }
  | { kind: 'addField'; container: JsonNodeRef; name: RedisText }
  /** `index` 是后端收到的下标；追加为 null */
  | { kind: 'insert'; array: JsonNodeRef; index: number | null }

/** 请求写的是哪个容器里的东西：修改的是节点的父节点（根就是根），新增、插入的是那个容器本身。 */
export function containerOfRequest(request: JsonWriteRequest): JsonNodeRef {
  switch (request.kind) {
    case 'edit':
      return refOfTrail(request.ref.trail.slice(0, -1))
    case 'addField':
      return request.container
    case 'insert':
      return request.array
  }
}

/**
 * 写失败的分流，按 code，不解析各家的错误文本：
 * - `keyGone`：key 已不在或已不是 JSON。对话框保留输入、就地说明，再给「重新检查 Key」；行级动作直接 `vanished`。
 * - `exists`：新增时名字已被占用，不关对话框。
 * - `unaddressable`：服务端不认这个名字拼出的路径，给「在这个对象的文本中编辑」。
 * - `targetGone`：目标或父路径已不在 / 已不是要求的种类，说明并刷新父节点。
 * - `invalid`：输入不是单个 JSON 值、有重复键：标出位置。
 * - `other`：照写句子与 detail（含 `redis.json_not_written`）。
 */
export type WriteFaultKind = 'keyGone' | 'exists' | 'unaddressable' | 'targetGone' | 'invalid' | 'other'

const FAULT_KINDS: Readonly<Record<string, WriteFaultKind>> = {
  'redis.json_key_changed': 'keyGone',
  'redis.json_path_exists': 'exists',
  'redis.json_path_unaddressable': 'unaddressable',
  'redis.json_path_missing': 'targetGone',
  'redis.json_node_changed': 'targetGone',
  'redis.json_invalid': 'invalid',
}

export function classifyWriteFault(code: string): WriteFaultKind {
  return FAULT_KINDS[code] ?? 'other'
}

/**
 * 修改值的对话框预填什么：标量是服务端的原文（JSON 写法，不经过数值转换），字符串是它的内容（字符串写法）。
 * `loadFull`：超过成员值上限没随窗口取回，要先「加载完整值」；`blocked`：不是 UTF-8，文本框改不了。
 */
export type EditInitial =
  /** `stringBlocked`：字符串写法用不了的原因（见 `stringModeBlocked`） */
  | { kind: 'text'; mode: JsonValueMode; text: string; stringBlocked: string | null }
  | { kind: 'loadFull' }
  | { kind: 'blocked'; reason: string }

export function editInitialOf(value: JsonValue): EditInitial {
  switch (value.kind) {
    case 'string':
      if (value.value === null) return { kind: 'loadFull' }
      if (isBinaryText(value.value)) return { kind: 'blocked', reason: t.json.write.binaryString }
      return stringInitial(value.value.text ?? '')
    case 'number':
      return { kind: 'text', mode: 'json', text: value.literal, stringBlocked: null }
    case 'boolean':
      return { kind: 'text', mode: 'json', text: value.value ? 'true' : 'false', stringBlocked: null }
    case 'null':
      return { kind: 'text', mode: 'json', text: 'null', stringBlocked: null }
    default:
      // 容器的修改走「以文本编辑」，不从这里来
      return { kind: 'blocked', reason: t.json.write.containerEdit }
  }
}

/**
 * 字符串写法用不了的原因：内容里有回车符（`\r`）。文本框会把 `\r\n` 与单独的 `\r` 都换成 `\n`，照着保存就悄悄丢了回车符。
 * JSON 写法里回车符写成转义的 `\r`，不受影响。
 */
export function stringModeBlocked(content: string): string | null {
  return content.includes('\r') ? t.json.write.crString : null
}

/**
 * 字符串的预填：通常是字符串写法、填内容；有回车符时改用 JSON 写法，填它的 JSON 字符串字面量。
 * `JSON.stringify` 在这里只是把一个字符串编码成字面量（转义 `"`、`\`、控制字符），不涉及数值，不是往返。
 */
export function stringInitial(content: string): EditInitial {
  const blocked = stringModeBlocked(content)
  return blocked
    ? { kind: 'text', mode: 'json', text: JSON.stringify(content), stringBlocked: blocked }
    : { kind: 'text', mode: 'string', text: content, stringBlocked: null }
}

/** 一个写入口：显不显示；显示了但做不了时的原因（置灰并写在 title 上）。只读会话由调用方统一置灰。 */
export interface WriteAction {
  visible: boolean
  blocked: string | null
}

export interface NodeWriteActions {
  /** 修改值（标量、字符串） */
  edit: WriteAction
  /** 新增字段（对象，含根） */
  addField: WriteAction
  /** 追加到末尾（数组） */
  append: WriteAction
  /** 在这一项之前 / 之后插入（父节点是数组） */
  insert: WriteAction
  /** 删除（非根） */
  remove: WriteAction
}

const HIDDEN: WriteAction = { visible: false, blocked: null }
const OPEN: WriteAction = { visible: true, blocked: null }

/** 一行上能做哪些写。原因在调用时取，随界面语言变。 */
export function writeActionsOf(row: JsonNodeRow): NodeWriteActions {
  const entry = row.entry
  const isRoot = row.parent === null
  const inArray = row.parent?.kind === 'array'

  if (entry?.state === 'unaddressable') {
    // 这个名字拼不成路径：按路径的写都做不了，只能到父节点的文本里改
    const blocked = { visible: true, blocked: t.json.write.unaddressable }
    return { edit: blocked, addField: HIDDEN, append: HIDDEN, insert: HIDDEN, remove: blocked }
  }
  if (entry?.state === 'missing') {
    return { edit: HIDDEN, addField: HIDDEN, append: HIDDEN, insert: HIDDEN, remove: HIDDEN }
  }

  const value = entry?.state === 'ok' ? entry.value : null
  const scalar = value !== null && value.kind !== 'object' && value.kind !== 'array'
  const binaryString = value?.kind === 'string' && value.value !== null && isBinaryText(value.value)
  return {
    edit: scalar ? { visible: true, blocked: binaryString ? t.json.write.binaryString : null } : HIDDEN,
    addField: value?.kind === 'object' ? OPEN : HIDDEN,
    append: value?.kind === 'array' ? OPEN : HIDDEN,
    insert: inArray ? OPEN : HIDDEN,
    remove: isRoot ? HIDDEN : OPEN,
  }
}

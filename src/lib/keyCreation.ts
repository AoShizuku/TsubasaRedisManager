import { base64FromBytes, base64FromText, bytesFromBase64 } from './redisText'
import type { CreateKeyValue, KeyExpiry } from '@/types/ipc'
import type { TtlDraft } from './ttl'
import { t } from '@/i18n'

export interface ByteDraft { text: string; encoding: 'text' | 'base64' }
export interface InitialRow { id: number; field: ByteDraft; value: ByteDraft; score: string }
export const CREATE_TYPES = ['string', 'hash', 'list', 'set', 'zset', 'stream'] as const
export type CreateType = typeof CREATE_TYPES[number]
export const newByteDraft = (): ByteDraft => ({ text: '', encoding: 'text' })

/**
 * 行数与总字节上限，`key_write.rs` 的 `MAX_ROWS` / `MAX_INITIAL_BYTES` 的副本（以后端为准）。
 * 新建 Key 的初始内容与 Stream 追加消息共用。行数前后端都拦，总字节只由后端拦。
 */
export const MAX_INITIAL_ROWS = 256
export const MAX_INITIAL_BYTES = 8 * 1024 * 1024

let initialRowId = 0
/** 行编辑的一行；`id` 只做 v-for 的 key，进程内递增即可。 */
export const newInitialRow = (): InitialRow => ({ id: initialRowId++, field: newByteDraft(), value: newByteDraft(), score: '0' })

export function encodeDraft(draft: ByteDraft): string {
  if (draft.encoding === 'text') return base64FromText(draft.text)
  const encoded = draft.text.replace(/\s/g, '')
  try {
    return base64FromBytes(bytesFromBase64(encoded))
  } catch {
    throw new Error(t.keyWrite.invalid.base64)
  }
}

export function initialValue(type: CreateType, string: ByteDraft, rows: InitialRow[]): CreateKeyValue {
  if (type === 'string') return { type, valueBase64: encodeDraft(string) }
  if (rows.length === 0 || rows.length > MAX_INITIAL_ROWS) throw new Error(t.keyWrite.invalid.rowCount(MAX_INITIAL_ROWS))
  if (type === 'hash' || type === 'stream') {
    const fields = rows.map(row => ({ fieldBase64: encodeDraft(row.field), valueBase64: encodeDraft(row.value) }))
    if (type === 'hash' && new Set(fields.map(field => field.fieldBase64)).size !== fields.length) {
      throw new Error(t.keyWrite.invalid.duplicateField)
    }
    return { type, fields }
  }
  const members = rows.map(row => encodeDraft(row.value))
  if (type !== 'list' && new Set(members).size !== members.length) throw new Error(t.keyWrite.invalid.duplicateMember)
  if (type === 'list') return { type, elementsBase64: members }
  if (type === 'set') return { type, membersBase64: members }
  return {
    type,
    members: rows.map((row, index) => {
      const score = row.score.trim()
      if (!/^[+-]?inf$/i.test(score) && (score === '' || !Number.isFinite(Number(score)))) {
        throw new Error(t.keyWrite.invalid.score(index + 1))
      }
      return { valueBase64: members[index], score }
    }),
  }
}

export function keyExpiry(draft: TtlDraft, preserve: boolean): KeyExpiry {
  if (preserve) return { mode: 'preserve' }
  if (draft.mode === 'persist') return { mode: 'persist' }
  const milliseconds = draft.mode === 'relative'
    ? Number(draft.amount) * draft.unit * 1000
    : new Date(draft.absolute).getTime()
  if (!Number.isSafeInteger(milliseconds) || milliseconds <= 0 || (draft.mode === 'absolute' && milliseconds <= Date.now())) {
    throw new Error(t.keyWrite.invalid.ttl)
  }
  return { mode: draft.mode, milliseconds }
}

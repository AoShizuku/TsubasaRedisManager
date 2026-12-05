import { t } from '@/i18n'

/**
 * Redis 类型元数据。
 *
 * 类型色只出现在三处：树/列表的圆点、标签页的圆点、Key 元信息头的徽标。
 * 表格内部不上色，否则密集数据会退化成色块墙。
 * 也刻意不给类型配图标 —— 六种类型没有公认图标，硬配只增加认知负担。
 */

export const KEY_TYPES = ['string', 'hash', 'list', 'set', 'zset', 'stream'] as const
export type KeyType = (typeof KEY_TYPES)[number]

/** TYPE 返回 none 表示 key 不存在。 */
export type KeyTypeOrNone = KeyType | 'none'

export interface KeyTypeMeta {
  /** 元信息头的文字徽标。类型名不翻译；未知类型那个词随界面语言，所以 `keyTypeMeta` 每次调用现取 */
  label: string
  /** 该类型的元素计数命令 */
  sizeCommand: string
}

const META: Record<KeyType, KeyTypeMeta> = {
  string: { label: 'STRING', sizeCommand: 'STRLEN' },
  hash: { label: 'HASH', sizeCommand: 'HLEN' },
  list: { label: 'LIST', sizeCommand: 'LLEN' },
  set: { label: 'SET', sizeCommand: 'SCARD' },
  zset: { label: 'ZSET', sizeCommand: 'ZCARD' },
  stream: { label: 'STREAM', sizeCommand: 'XLEN' },
}

export function isKeyType(value: string | null | undefined): value is KeyType {
  return !!value && (KEY_TYPES as readonly string[]).includes(value)
}

export function keyTypeMeta(type: string | null | undefined): KeyTypeMeta {
  return isKeyType(type) ? META[type] : { label: t.viewer.type.unknown, sizeCommand: 'TYPE' }
}

/**
 * 元信息头的元素计数，如 `9 字段` / `24 成员`。量词随类型变，英文还要按数量分单复数，
 * 所以是函数而不是表上的字段。数字带 `{b}` 标记（加粗），用 `MarkedText` 渲染。
 */
export function keyTypeSizeLabel(type: string | null | undefined, size: number): string {
  const sizes = t.viewer.type.size
  return isKeyType(type) ? sizes[type](size) : sizes.unknown(size)
}

/** 色点与徽标共用的 class 后缀；未知类型退回中性灰。 */
export function keyTypeClass(type: string | null | undefined): string {
  return isKeyType(type) ? type : 'none'
}

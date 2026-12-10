import { t } from '@/i18n'
import type { JsonKind } from '@/types/ipc'

/**
 * Redis 类型元数据。
 *
 * 类型色只出现在三处：树/列表的圆点、标签页的圆点、Key 元信息头的徽标。
 * 表格内部不上色，否则密集数据会退化成色块墙。
 * 也刻意不给类型配图标 —— 这些类型没有公认图标，硬配只增加认知负担。
 *
 * 类型 id 由后端给出：内建类型就是 `TYPE` 的回复，模块类型由后端换成稳定 id
 * （`ReJSON-RL` → `json`），没登记的原样透传、这里显示「未知」。见 doc/backend/ipc-contract.md「类型识别」。
 * 新建 Key 能建哪几种不看这张表，以 `keyCreation.ts` 的 `CREATE_TYPES` 为准。
 */

export const KEY_TYPES = ['string', 'hash', 'list', 'set', 'zset', 'stream', 'json'] as const
export type KeyType = (typeof KEY_TYPES)[number]

/** TYPE 返回 none 表示 key 不存在。 */
export type KeyTypeOrNone = KeyType | 'none'

export interface KeyTypeMeta {
  /** 元信息头的文字徽标。类型名不翻译；未知类型那个词随界面语言，所以 `keyTypeMeta` 每次调用现取 */
  label: string
}

const META: Record<KeyType, KeyTypeMeta> = {
  string: { label: 'STRING' },
  hash: { label: 'HASH' },
  list: { label: 'LIST' },
  set: { label: 'SET' },
  zset: { label: 'ZSET' },
  stream: { label: 'STREAM' },
  json: { label: 'JSON' },
}

export function isKeyType(value: string | null | undefined): value is KeyType {
  return !!value && (KEY_TYPES as readonly string[]).includes(value)
}

export function keyTypeMeta(type: string | null | undefined): KeyTypeMeta {
  return isKeyType(type) ? META[type] : { label: t.viewer.type.unknown }
}

/**
 * 元信息头的元素计数，如 `9 字段` / `24 成员`。量词随类型变，英文还要按数量分单复数，
 * 所以是函数而不是表上的字段。数字带 `{b}` 标记（加粗），用 `MarkedText` 渲染。
 *
 * JSON 的量词随根的种类变（`KeyMeta.json.root`）：对象是字段、数组是项、字符串是字节。
 * 其他标量后端不给大小，走不到这里；根的种类缺失时退回中性的「项」。
 */
export function keyTypeSizeLabel(type: string | null | undefined, size: number, jsonRoot: JsonKind | null = null): string {
  const sizes = t.viewer.type.size
  if (!isKeyType(type)) return sizes.unknown(size)
  if (type === 'json') {
    return jsonRoot === 'object' || jsonRoot === 'array' || jsonRoot === 'string'
      ? sizes.json[jsonRoot](size)
      : sizes.unknown(size)
  }
  return sizes[type](size)
}

/** 色点与徽标共用的 class 后缀；未知类型退回中性灰。 */
export function keyTypeClass(type: string | null | undefined): string {
  return isKeyType(type) ? type : 'none'
}

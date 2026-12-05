import type zh from './zh'

/**
 * 把中文词典的字面量类型放宽成 `string`，函数保留参数签名。
 *
 * 英文词典标注为 `Messages`：少一条、多一条、函数参数对不上，vue-tsc 直接报错，
 * 完整性检查因此不需要另写工具（doc/frontend/i18n.md「词典」）。
 */
type Widen<T> = T extends string
  ? string
  : T extends (...args: infer A) => infer R
    ? (...args: A) => Widen<R>
    : { readonly [K in keyof T]: Widen<T[K]> }

export type Messages = Widen<typeof zh>

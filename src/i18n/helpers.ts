/*
 * 词典函数共用的小工具。不依赖 src/i18n 以外的模块：词典被 lib/ 与 store 引用，
 * 反过来引用它们就成环。
 */

/** 千分位。两种语言都用 en-US 的逗号（doc/frontend/i18n.md「不翻译的东西」）。 */
export function count(value: number): string {
  return value.toLocaleString('en-US')
}

/** 英文的单复数：恰好为 1 时用单数。中文词典不需要它。 */
export function plural(n: number, one: string, other: string): string {
  return n === 1 ? one : other
}

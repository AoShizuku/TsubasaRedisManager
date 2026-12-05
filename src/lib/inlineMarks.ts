/*
 * 词典条目里句内标记的拆分：一句话是一个条目，加粗的数字、等宽的 ID 用标记圈出来，渲染时拆开
 * （doc/frontend/i18n.md「词典」：整句是一个条目）。
 *
 * - `{b}…{/b}`：加粗；`{code}…{/code}`：等宽（数据）。
 * - `{input}`：句子中间的输入框，用 `splitAtInput` 拆成前后两段。
 *
 * 标记里只放数字、ID 这类不会含花括号的内容。
 */

export interface MarkedPart {
  text: string
  mark: 'b' | 'code' | null
}

const MARK = /\{(b|code)\}([\s\S]*?)\{\/\1\}/g

/** 按 `{b}` / `{code}` 拆成若干段，顺序同原句；没有标记时回一段普通文本。 */
export function markedParts(text: string): MarkedPart[] {
  const parts: MarkedPart[] = []
  let last = 0
  for (const match of text.matchAll(MARK)) {
    if (match.index > last) parts.push({ text: text.slice(last, match.index), mark: null })
    parts.push({ text: match[2], mark: match[1] === 'b' ? 'b' : 'code' })
    last = match.index + match[0].length
  }
  if (last < text.length) parts.push({ text: text.slice(last), mark: null })
  return parts
}

/** 按 `{input}` 拆成输入框前、后两段，去掉首尾空白（两段与输入框之间的间距由布局给）。 */
export function splitAtInput(text: string): { before: string; after: string } {
  const at = text.indexOf('{input}')
  if (at < 0) return { before: text.trim(), after: '' }
  return { before: text.slice(0, at).trim(), after: text.slice(at + '{input}'.length).trim() }
}

/*
 * 词典整句里的句内标记。一句话是一个条目（doc/frontend/i18n.md「词典」），要单独排版的片段在句子里圈出来，
 * 渲染时才切开：
 *
 * - `{b}…{/b}`：加粗（数字、时刻）；
 * - `{code}…{/code}`：等宽（ID、命令名这类数据）；
 * - `{input}`：句子中间的输入框。
 *
 * 渲染走 `components/ui/MarkedText.vue`。标记不嵌套；标记里只放不含花括号的内容。
 * 认不出的花括号（没配对、不认识的名字）原样当文本。
 *
 * 不依赖 src/i18n 以外的模块，理由同 helpers.ts。
 */

/** 切出来的一段：`text` 原样作文本，`b` 加粗，`code` 等宽，`input` 是输入框的位置（`text` 为空）。 */
export interface MarkedPart {
  kind: 'text' | 'b' | 'code' | 'input'
  text: string
}

const MARKS = /\{(b|code)\}([\s\S]*?)\{\/\1\}|\{input\}/g

/** 按标记切成段，顺序同原句；标记外的文字（含首尾空格）原样保留，不产生空段。 */
export function markedParts(text: string): MarkedPart[] {
  const parts: MarkedPart[] = []
  let last = 0
  for (const match of text.matchAll(MARKS)) {
    if (match.index > last) parts.push({ kind: 'text', text: text.slice(last, match.index) })
    const kind = match[1] as 'b' | 'code' | undefined
    parts.push(kind ? { kind, text: match[2] } : { kind: 'input', text: '' })
    last = match.index + match[0].length
  }
  if (last < text.length) parts.push({ kind: 'text', text: text.slice(last) })
  return parts
}

/** 同一句在不需要排版的地方（纯文本位置）用：去掉标记、保留内容。 */
export function stripMarks(text: string): string {
  return markedParts(text)
    .map((part) => part.text)
    .join('')
}

/**
 * 按 `{input}` 拆成输入框前、后两段，去掉首尾空白（两段与输入框之间的间距由布局给）。
 * 给前后两段要各自包一层元素的地方用；文本与输入框直接排在一起时用 `MarkedText` 的 `input` 插槽。
 */
export function splitAtInput(text: string): { before: string; after: string } {
  const at = text.indexOf('{input}')
  if (at < 0) return { before: text.trim(), after: '' }
  return { before: text.slice(0, at).trim(), after: text.slice(at + '{input}'.length).trim() }
}

/**
 * 词典整句里用 `{b}…{/b}` 标出要加粗的读数（数字、时刻）。整句仍是一个条目，渲染时按标记拆段：
 * 加粗段渲染成 `<b class="num">`，其余原样；不需要加粗的地方用 `stripMarks` 去掉标记。
 * 见 doc/frontend/i18n.md「词典」。
 */
export interface MarkedSegment {
  text: string
  bold: boolean
}

const MARK = /\{b\}([\s\S]*?)\{\/b\}/g

export function splitBold(text: string): MarkedSegment[] {
  const segments: MarkedSegment[] = []
  let last = 0
  for (const match of text.matchAll(MARK)) {
    if (match.index > last) segments.push({ text: text.slice(last, match.index), bold: false })
    segments.push({ text: match[1], bold: true })
    last = match.index + match[0].length
  }
  if (last < text.length) segments.push({ text: text.slice(last), bold: false })
  return segments
}

export function stripMarks(text: string): string {
  return text.replace(MARK, '$1')
}

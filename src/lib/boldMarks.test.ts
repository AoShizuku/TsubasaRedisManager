import { describe, expect, it } from 'vitest'
import { splitBold, stripMarks } from './boldMarks'

describe('splitBold', () => {
  it('按 {b}…{/b} 拆段，标记外的文字原样保留（含首尾空格）', () => {
    expect(splitBold('已选中的 {b}1,234{/b} 个 Key')).toEqual([
      { text: '已选中的 ', bold: false },
      { text: '1,234', bold: true },
      { text: ' 个 Key', bold: false },
    ])
  })

  it('加粗段在句首或句尾时不产生空段', () => {
    expect(splitBold('{b}3{/b} selected keys')).toEqual([
      { text: '3', bold: true },
      { text: ' selected keys', bold: false },
    ])
    expect(splitBold('Expires at {b}2026-07-26 10:21:20{/b}')).toEqual([
      { text: 'Expires at ', bold: false },
      { text: '2026-07-26 10:21:20', bold: true },
    ])
  })

  it('没有标记就是一整段', () => {
    expect(splitBold('不过期')).toEqual([{ text: '不过期', bold: false }])
  })
})

describe('stripMarks', () => {
  it('去掉标记、保留内容', () => {
    expect(stripMarks('到期于 {b}2026-07-26 10:21:20{/b}')).toBe('到期于 2026-07-26 10:21:20')
  })
})

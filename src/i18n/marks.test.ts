import { describe, expect, it } from 'vitest'
import { markedParts, splitAtInput, stripMarks } from './marks'

describe('markedParts', () => {
  it('按标记切段，标记外的文字原样保留（含首尾空格）', () => {
    expect(markedParts('已选中的 {b}1,234{/b} 个 Key')).toEqual([
      { kind: 'text', text: '已选中的 ' },
      { kind: 'b', text: '1,234' },
      { kind: 'text', text: ' 个 Key' },
    ])
    expect(markedParts('ID 大于 {code}1-0{/code}、不大于 {code}5-0{/code} 的消息')).toEqual([
      { kind: 'text', text: 'ID 大于 ' },
      { kind: 'code', text: '1-0' },
      { kind: 'text', text: '、不大于 ' },
      { kind: 'code', text: '5-0' },
      { kind: 'text', text: ' 的消息' },
    ])
    expect(markedParts('只认领闲置至少 {input} 毫秒的')).toEqual([
      { kind: 'text', text: '只认领闲置至少 ' },
      { kind: 'input', text: '' },
      { kind: 'text', text: ' 毫秒的' },
    ])
  })

  it('标记在句首或句尾时不产生空段', () => {
    expect(markedParts('{b}3{/b} selected')).toEqual([
      { kind: 'b', text: '3' },
      { kind: 'text', text: ' selected' },
    ])
    expect(markedParts('Expires at {b}2026-07-26 10:21:20{/b}')).toEqual([
      { kind: 'text', text: 'Expires at ' },
      { kind: 'b', text: '2026-07-26 10:21:20' },
    ])
    expect(markedParts('Delete entries before {input}')).toEqual([
      { kind: 'text', text: 'Delete entries before ' },
      { kind: 'input', text: '' },
    ])
  })

  it('标记里的 `$` 等字符原样保留', () => {
    expect(markedParts('只收以后的新消息（{code}${/code}）')).toEqual([
      { kind: 'text', text: '只收以后的新消息（' },
      { kind: 'code', text: '$' },
      { kind: 'text', text: '）' },
    ])
  })

  it('没有标记是一整段，空串没有段', () => {
    expect(markedParts('不过期')).toEqual([{ kind: 'text', text: '不过期' }])
    expect(markedParts('')).toEqual([])
  })

  it('没配对或不认识的花括号原样当文本', () => {
    expect(markedParts('{b}open')).toEqual([{ kind: 'text', text: '{b}open' }])
    expect(markedParts('a {b}b{/code} {x} c')).toEqual([{ kind: 'text', text: 'a {b}b{/code} {x} c' }])
  })
})

describe('stripMarks', () => {
  it('去掉标记、保留内容', () => {
    expect(stripMarks('到期于 {b}2026-07-26 10:21:20{/b}')).toBe('到期于 2026-07-26 10:21:20')
    expect(stripMarks('最早的是 {code}1-0{/code}。')).toBe('最早的是 1-0。')
  })
})

describe('splitAtInput', () => {
  it('在输入框处切成前后两段，两段去掉首尾空白', () => {
    expect(splitAtInput('保留最新 {input} 条，删除更早的')).toEqual({ before: '保留最新', after: '条，删除更早的' })
    expect(splitAtInput('Delete entries before {input}')).toEqual({ before: 'Delete entries before', after: '' })
  })

  it('没有输入框时整句都在前段', () => {
    expect(splitAtInput('no input')).toEqual({ before: 'no input', after: '' })
  })
})

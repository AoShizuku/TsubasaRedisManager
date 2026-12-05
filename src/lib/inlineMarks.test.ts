import { describe, expect, it } from 'vitest'
import { markedParts, splitAtInput } from './inlineMarks'

describe('markedParts', () => {
  it('splits bold and code marks in order, keeping surrounding spaces', () => {
    expect(markedParts('将删除最多 {b}1,234{/b} 条')).toEqual([
      { text: '将删除最多 ', mark: null },
      { text: '1,234', mark: 'b' },
      { text: ' 条', mark: null },
    ])
    expect(markedParts('{b}3{/b} selected')).toEqual([
      { text: '3', mark: 'b' },
      { text: ' selected', mark: null },
    ])
    expect(markedParts('earliest is {code}1-0{/code}.')).toEqual([
      { text: 'earliest is ', mark: null },
      { text: '1-0', mark: 'code' },
      { text: '.', mark: null },
    ])
  })
  it('returns plain text as one part and leaves unmatched marks alone', () => {
    expect(markedParts('plain')).toEqual([{ text: 'plain', mark: null }])
    expect(markedParts('{b}open')).toEqual([{ text: '{b}open', mark: null }])
    expect(markedParts('{b}x{/code}')).toEqual([{ text: '{b}x{/code}', mark: null }])
  })
})

describe('splitAtInput', () => {
  it('splits around the input and trims both sides', () => {
    expect(splitAtInput('保留最新 {input} 条，删除更早的')).toEqual({ before: '保留最新', after: '条，删除更早的' })
    expect(splitAtInput('Delete entries before {input}')).toEqual({ before: 'Delete entries before', after: '' })
    expect(splitAtInput('no input')).toEqual({ before: 'no input', after: '' })
  })
})

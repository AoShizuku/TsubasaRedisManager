import { describe, expect, it } from 'vitest'
import { scopeAffected, scopeReady, scopeTaskArgs } from './keyScope'
import { textKeyId } from './redisKey'

describe('scopeReady', () => {
  it('显式列表至少要勾一个', () => {
    expect(scopeReady('keys', 0, 'cache:*')).toBe(false)
    expect(scopeReady('keys', 3, '')).toBe(true)
  })

  it('模式 trim 之后不能为空', () => {
    expect(scopeReady('pattern', 3, '   ')).toBe(false)
    expect(scopeReady('pattern', 0, ' cache:* ')).toBe(true)
  })
})

describe('scopeAffected', () => {
  it('显式列表的数量是确定的', () => {
    expect(scopeAffected('keys', 128, null)).toBe(128)
  })

  it('模式没试算就是未知，不编数字', () => {
    expect(scopeAffected('pattern', 128, null)).toBeNull()
    expect(scopeAffected('pattern', 128, 12431)).toBe(12431)
  })
})

describe('scopeTaskArgs', () => {
  it('只发选中的那一种作用范围', () => {
    expect(scopeTaskArgs('keys', [textKeyId('a'), textKeyId('b')], 'cache:*')).toEqual({
      keysBase64: ['YQ==', 'Yg=='],
      patterns: [],
    })
    expect(scopeTaskArgs('pattern', [textKeyId('a')], 'cache:*')).toEqual({ keysBase64: [], patterns: ['cache:*'] })
  })

  it('模式只 trim、不补 *', () => {
    expect(scopeTaskArgs('pattern', [], '  cache:page:home ').patterns).toEqual(['cache:page:home'])
  })
})

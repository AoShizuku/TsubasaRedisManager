import { describe, expect, it } from 'vitest'
import { CREATE_TYPES } from './keyCreation'
import { isKeyType, keyTypeClass, keyTypeMeta, keyTypeSizeLabel } from './keyTypes'

describe('json 类型', () => {
  it('后端归一后的 json 是认得的类型，色点与徽标用预留的 .json 类', () => {
    expect(isKeyType('json')).toBe(true)
    expect(keyTypeMeta('json').label).toBe('JSON')
    expect(keyTypeClass('json')).toBe('json')
  })

  it('没登记的模块类型原样透传，前端显示未知', () => {
    for (const raw of ['ReJSON-RL', 'TSDB-TYPE', 'vectorset']) {
      expect(isKeyType(raw)).toBe(false)
      expect(keyTypeClass(raw)).toBe('none')
      expect(keyTypeMeta(raw).label).toBe('未知')
    }
  })

  it('大小的量词随根的种类变', () => {
    expect(keyTypeSizeLabel('json', 3, 'object')).toBe('{b}3{/b} 字段')
    expect(keyTypeSizeLabel('json', 1200, 'array')).toBe('{b}1,200{/b} 项')
    expect(keyTypeSizeLabel('json', 8, 'string')).toBe('{b}8{/b} 字节')
    // 根的种类缺失时退回中性的「项」，不冒用别的类型的量词
    expect(keyTypeSizeLabel('json', 2, null)).toBe('{b}2{/b} 项')
    expect(keyTypeSizeLabel('json', 2, 'number')).toBe('{b}2{/b} 项')
  })

  it('不影响内建类型与未知类型的量词', () => {
    expect(keyTypeSizeLabel('hash', 9)).toBe('{b}9{/b} 字段')
    expect(keyTypeSizeLabel('hash', 9, 'array')).toBe('{b}9{/b} 字段')
    expect(keyTypeSizeLabel('TSDB-TYPE', 4)).toBe('{b}4{/b} 项')
  })

  it('新建 Key 对话框不因此出现 json', () => {
    expect(CREATE_TYPES as readonly string[]).not.toContain('json')
  })
})

import { describe, expect, it } from 'vitest'
import {
  bytesLabel,
  isBinaryKey,
  keyFromId,
  keyHasPrefix,
  keyId,
  keyIdBase64,
  keyIdBytes,
  keyIdText,
  keyLabel,
  splitKey,
  textKeyId,
} from './redisKey'
import { base64FromBytes, textValue } from './redisText'

function binary(...bytes: number[]) {
  return keyId({ text: null, base64: base64FromBytes(new Uint8Array(bytes)), totalBytes: null })
}

function ascii(text: string): number[] {
  return Array.from(new TextEncoder().encode(text))
}

describe('keyId', () => {
  it('普通文本 key 的身份就是原文', () => {
    expect(keyId(textValue('user:1'))).toBe('user:1')
    expect(textKeyId('user:1')).toBe('user:1')
  })

  it('以 \\0、\\0t、\\0b 开头的文本 key 与二进制 key 互不相撞', () => {
    const ids = [
      keyId(textValue('\0')),
      keyId(textValue('\0t')),
      keyId(textValue('\0b')),
      keyId(textValue('\0bAA==')),
      keyId(textValue('\0tx')),
      keyId(textValue('t')),
      keyId(textValue('b')),
      binary(0),
      binary(0xff),
      binary(),
    ]
    expect(new Set(ids).size).toBe(ids.length)
  })

  it('可逆：身份带着全部字节', () => {
    for (const key of [textValue('a'), textValue('\0lead'), textValue('')]) {
      expect(keyFromId(keyId(key))).toEqual(key)
    }
    const id = binary(0xff, 0xfe)
    expect(isBinaryKey(id)).toBe(true)
    expect(keyIdText(id)).toBeNull()
    expect(Array.from(keyIdBytes(id))).toEqual([0xff, 0xfe])
    expect(keyIdBase64(id)).toBe('//4=')
    expect(keyIdBase64(textKeyId('\0lead'))).toBe(btoa('\0lead'))
    expect(isBinaryKey(textKeyId('\0bAA=='))).toBe(false)
  })
})

describe('keyLabel', () => {
  it('合法 UTF-8 片段原样显示，非法字节写成 \\xNN', () => {
    expect(keyLabel(binary(...ascii('订单:'), 0xff))).toBe('订单:\\xff')
    expect(keyLabel(binary(0xff, 0xfe, ...ascii(':bin')))).toBe('\\xff\\xfe:bin')
  })

  it('需要转义时控制字符写成 \\xNN、反斜杠写成 \\\\', () => {
    expect(keyLabel(textKeyId('\0lead'))).toBe('\\x00lead')
    expect(keyLabel(textKeyId('a\nb\\c'))).toBe('a\\x0ab\\\\c')
    expect(keyLabel(binary(...ascii('a\\'), 0xff))).toBe('a\\\\\\xff')
  })

  it('普通文本 key 原样显示，反斜杠不加倍', () => {
    expect(keyLabel(textKeyId('C:\\temp'))).toBe('C:\\temp')
    expect(keyLabel(textKeyId('a\\x41'))).toBe('a\\x41')
  })

  it('拒绝过长编码与代理区，逐字节转义', () => {
    expect(bytesLabel(new Uint8Array([0xc0, 0x80]))).toBe('\\xc0\\x80')
    expect(bytesLabel(new Uint8Array([0xed, 0xa0, 0x80]))).toBe('\\xed\\xa0\\x80')
    expect(bytesLabel(new Uint8Array([0xe4, 0xb8]))).toBe('\\xe4\\xb8')
    expect(bytesLabel(new Uint8Array([0xf0, 0x9f, 0x98, 0x80]))).toBe('😀')
  })
})

describe('keyHasPrefix', () => {
  it('按字节比，二进制 key 也认文本前缀', () => {
    expect(keyHasPrefix(binary(...ascii('user:'), 0xff), 'user:')).toBe(true)
    expect(keyHasPrefix(binary(...ascii('use'), 0xff), 'user:')).toBe(false)
    expect(keyHasPrefix(textKeyId('\0lead:1'), '\0lead:')).toBe(true)
    expect(keyHasPrefix(textKeyId('user:1'), 'user:')).toBe(true)
  })
})

describe('splitKey', () => {
  it('文本 key 按分隔符切', () => {
    expect(splitKey(textKeyId('a:b:c'), ':')).toEqual({ segments: ['a', 'b', 'c'], binaryTail: null })
    expect(splitKey(textKeyId('a:b'), '')).toEqual({ segments: ['a:b'], binaryTail: null })
  })

  it('二进制段之后整体成为一片叶子', () => {
    expect(splitKey(binary(...ascii('user:'), 0xff, 0xfe, ...ascii(':1')), ':')).toEqual({
      segments: ['user'],
      binaryTail: '\\xff\\xfe:1',
    })
    expect(splitKey(binary(...ascii('a:b:'), 0xff), ':')).toEqual({
      segments: ['a', 'b'],
      binaryTail: '\\xff',
    })
  })

  it('前缀本身是二进制的 key 落在根上', () => {
    expect(splitKey(binary(0xff, 0xfe, ...ascii(':bin')), ':')).toEqual({
      segments: [],
      binaryTail: '\\xff\\xfe:bin',
    })
  })

  it('U+FEFF 是普通字符：开头或中间都不被吞掉，切段不落错文件夹', () => {
    const bom = [0xef, 0xbb, 0xbf]
    // 单独一个 BOM 解成空串的话，这里会是 `\x00`（不存在的 NUL）或干脆少一个字符
    expect(bytesLabel(new Uint8Array(bom))).toBe('\ufeff')
    const leading = binary(...bom, ...ascii('a:'), 0xff)
    expect(keyLabel(leading)).toBe('\ufeffa:\\xff')
    // 段被剥掉 BOM 的话会落进文件夹 `a`，而 `a` 的 MATCH 与批量操作覆盖不到它
    expect(splitKey(leading, ':')).toEqual({ segments: ['\ufeffa'], binaryTail: '\\xff' })
    expect(keyHasPrefix(leading, '\ufeffa:')).toBe(true)
    expect(keyHasPrefix(leading, 'a:')).toBe(false)

    const middle = binary(...ascii('a'), ...bom, ...ascii('b:'), ...bom, 0xff)
    expect(keyLabel(middle)).toBe('a\ufeffb:\ufeff\\xff')
    expect(splitKey(middle, ':')).toEqual({ segments: ['a\ufeffb'], binaryTail: '\ufeff\\xff' })
    expect(splitKey(binary(...ascii('x:'), ...bom, ...ascii(':'), 0xff), ':')).toEqual({
      segments: ['x', '\ufeff'],
      binaryTail: '\\xff',
    })
  })

  it('文本 key 里的 U+FEFF 原样保留', () => {
    const id = textKeyId('\ufeffa:b')
    expect(keyLabel(id)).toBe('\ufeffa:b')
    expect(splitKey(id, ':')).toEqual({ segments: ['\ufeffa', 'b'], binaryTail: null })
    expect(Array.from(keyIdBytes(id)).slice(0, 3)).toEqual([0xef, 0xbb, 0xbf])
  })

  it('多字节分隔符按字节匹配', () => {
    expect(splitKey(binary(...ascii('a::b::'), 0xff), '::')).toEqual({
      segments: ['a', 'b'],
      binaryTail: '\\xff',
    })
  })
})

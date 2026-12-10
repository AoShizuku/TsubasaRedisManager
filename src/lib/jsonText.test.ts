import { describe, expect, it } from 'vitest'
import {
  locateTopLevelKey,
  lossyText,
  offsetOf,
  positionAt,
  positionFromByteColumn,
  presentJsonText,
  utf8Length,
} from './jsonText'
import { prettyJson } from './redisValue'

const utf8 = (text: string) => new TextEncoder().encode(text)

/** 找到的那一段原文；找不到为 null */
function keyAt(text: string, name: string | Uint8Array): string | null {
  const range = locateTopLevelKey(text, typeof name === 'string' ? utf8(name) : name)
  return range ? text.slice(range.start, range.end) : null
}

describe('locateTopLevelKey', () => {
  it('只认根对象深度 1 上的键：更深层的同名键、值里的同样文字都不算', () => {
    const text = '{"x":{"target":1},"y":"target","z":["target",{"target":2}],"target":3}'
    const range = locateTopLevelKey(text, utf8('target'))
    expect(range).not.toBeNull()
    expect(text.slice(range!.start, range!.end)).toBe('"target"')
    // 是最后那个，不是前面任何一处
    expect(range!.start).toBe(text.lastIndexOf('"target"'))
  })

  it('值是带引号与冒号的字符串时不会把它当成键', () => {
    const text = '{"a":"\\"b\\":1, \\"c","b":2}'
    expect(locateTopLevelKey(text, utf8('b'))?.start).toBe(text.indexOf('"b":2'))
  })

  it('解掉转义再比：\\" \\\\ \\/ 控制字符与 \\uXXXX', () => {
    expect(keyAt('{"a\\"b":1}', 'a"b')).toBe('"a\\"b"')
    expect(keyAt('{"a\\\\b":1}', 'a\\b')).toBe('"a\\\\b"')
    expect(keyAt('{"a\\/b":1}', 'a/b')).toBe('"a\\/b"')
    expect(keyAt('{"tab\\there":1}', 'tab\there')).toBe('"tab\\there"')
    expect(keyAt('{"caf\\u00e9":1}', 'café')).toBe('"caf\\u00e9"')
    expect(keyAt('{"nul\\u0000":1}', 'nul\u0000')).toBe('"nul\\u0000"')
  })

  it('代理对：转义写法与原文写法的 emoji 都认', () => {
    expect(keyAt('{"\\ud83d\\ude00":1}', '😀')).toBe('"\\ud83d\\ude00"')
    expect(keyAt('{"😀":1}', '😀')).toBe('"😀"')
    expect(keyAt('{"\\ud83d\\ude00x":1}', '😀')).toBeNull()
  })

  it('中文与转义写法的中文', () => {
    expect(keyAt('{"名字":1,"中文":2}', '中文')).toBe('"中文"')
    expect(keyAt('{"\\u4e2d\\u6587":2}', '中文')).toBe('"\\u4e2d\\u6587"')
  })

  it('空名字与首尾空白的名字：逐码元比较，不修剪', () => {
    const text = '{"a":1," a ":2,"":3,"a ":4}'
    expect(locateTopLevelKey(text, utf8(''))?.start).toBe(text.indexOf('"":3'))
    expect(locateTopLevelKey(text, utf8(' a '))?.start).toBe(text.indexOf('" a "'))
    expect(locateTopLevelKey(text, utf8('a '))?.start).toBe(text.indexOf('"a ":4'))
    expect(locateTopLevelKey(text, utf8('a'))?.start).toBe(1)
    expect(locateTopLevelKey(text, utf8('\ta'))).toBeNull()
  })

  it('不做 Unicode 归一：组合字符与预组合字符是两个名字', () => {
    expect(keyAt('{"e\\u0301":1}', 'é')).toBeNull()
    expect(keyAt('{"e\\u0301":1}', 'é')).toBe('"e\\u0301"')
  })

  it('排版过的文本（缩进、换行）同样认', () => {
    const pretty = prettyJson('{"a":{"b":[1,{"c":2}]},"c":"x","d":null}')!
    const range = locateTopLevelKey(pretty, utf8('c'))
    expect(pretty.slice(range!.start, range!.end)).toBe('"c"')
    // 第 6 行是更深一层的 "c"，不能落在那里
    expect(positionAt(pretty, range!.start)).toEqual({ line: 10, column: 3 })
  })

  it('名字按 UTF-8 解码：非法字节换成 U+FFFD 再比（与显示含非 UTF-8 的文本同一口径）', () => {
    expect(keyAt('{"a�":1}', new Uint8Array([0x61, 0xff]))).toBe('"a�"')
    // 开头的 U+FEFF 是名字的一部分，不能当字节序标记吃掉
    expect(keyAt('{"\\ufeffa":1,"a":2}', new Uint8Array([0xef, 0xbb, 0xbf, 0x61]))).toBe('"\\ufeffa"')
  })

  it('根不是对象、找不到、文本不完整：都是 null，不抛错', () => {
    expect(keyAt('["a",{"a":1}]', 'a')).toBeNull()
    expect(keyAt('"a"', 'a')).toBeNull()
    expect(keyAt('{"b":1}', 'a')).toBeNull()
    expect(keyAt('{"a', 'a')).toBeNull()
    expect(keyAt('{"\\x":1}', 'a')).toBeNull()
    expect(keyAt('', 'a')).toBeNull()
    // 根合上之后的东西不算
    expect(keyAt('{"b":1}{"a":2}', 'a')).toBeNull()
  })
})

describe('positionAt', () => {
  it('行列从 1 起，列按 UTF-16 码元', () => {
    const text = 'ab\n中😀x\n'
    expect(positionAt(text, 0)).toEqual({ line: 1, column: 1 })
    expect(positionAt(text, 3)).toEqual({ line: 2, column: 1 })
    expect(positionAt(text, text.indexOf('x'))).toEqual({ line: 2, column: 4 })
    expect(positionAt(text, 999)).toEqual({ line: 3, column: 1 })
  })
})

describe('positionFromByteColumn', () => {
  it('ASCII 行里字节列就是编辑器的列', () => {
    expect(positionFromByteColumn('{\n  "a": tru\n}', 2, 8)).toEqual({ line: 2, column: 8 })
  })

  it('一行里有中文与 emoji 时按 UTF-8 字节换算', () => {
    // "中" 3 字节、"😀" 4 字节、2 个 UTF-16 码元
    const text = '{"中😀":x}'
    const byteColumn = new TextEncoder().encode('{"中😀":').length + 1
    expect(positionFromByteColumn(text, 1, byteColumn)).toEqual({ line: 1, column: text.indexOf('x') + 1 })
  })

  it('越过行尾或行数时落在最后能落的地方', () => {
    expect(positionFromByteColumn('ab\ncd', 2, 99)).toEqual({ line: 2, column: 3 })
    expect(positionFromByteColumn('ab\ncd', 9, 1)).toEqual({ line: 2, column: 1 })
    expect(positionFromByteColumn('ab', 1, 0)).toEqual({ line: 1, column: 1 })
  })
})

describe('lossyText', () => {
  it('UTF-8 原样；非 UTF-8 按 UTF-8 解，非法字节换成 U+FFFD', () => {
    expect(lossyText({ text: '{"a":1}', base64: null, totalBytes: null })).toBe('{"a":1}')
    // {"a":"\xff"}
    expect(lossyText({ text: null, base64: btoa('{"a":"\xff"}'), totalBytes: null })).toBe('{"a":"�"}')
  })
})

describe('utf8Length', () => {
  it('与 TextEncoder 的结果一致，含中文、emoji 与孤立的代理码元', () => {
    for (const text of ['', 'abc', '中文', '😀x', 'é\u0301', '\ud83d', 'a\ude00b', '\u0000\u007f\u0080\u07ff\u0800\uffff']) {
      expect(utf8Length(text)).toBe(new TextEncoder().encode(text).length)
    }
  })
})

describe('offsetOf', () => {
  it('是 positionAt 的反过来，超出就夹到行尾与文本末尾', () => {
    const text = 'ab\n中😀x\n'
    for (let offset = 0; offset <= text.length; offset += 1) {
      // 落在代理对中间的下标换算回来会落到同一个位置，跳过
      if (offset === 5) continue
      expect(offsetOf(text, positionAt(text, offset))).toBe(offset)
    }
    expect(offsetOf(text, { line: 1, column: 99 })).toBe(2)
    expect(offsetOf(text, { line: 9, column: 1 })).toBe(text.length)
  })
})

describe('presentJsonText', () => {
  const raw = '[{"n":12345678901234567890,"f":1.0}]'

  it('没截断：按设置排版，只动空白，大整数与 1.0 原样', () => {
    expect(presentJsonText({ text: raw, base64: null, totalBytes: null }, true)).toEqual({
      text: '[\n  {\n    "n": 12345678901234567890,\n    "f": 1.0\n  }\n]',
      truncated: null,
      binary: false,
    })
    expect(presentJsonText({ text: raw, base64: null, totalBytes: null }, false).text).toBe(raw)
  })

  it('截断了：不排版，写明取回的与完整的字节数', () => {
    const shown = presentJsonText({ text: '[{"a":"中', base64: null, totalBytes: 9_000_000 }, true)
    expect(shown.text).toBe('[{"a":"中')
    expect(shown.truncated).toEqual({ shown: 10, total: 9_000_000 })
  })

  it('含非 UTF-8：按 UTF-8 显示、标成二进制', () => {
    const shown = presentJsonText({ text: null, base64: btoa('["\xff"]'), totalBytes: null }, true)
    expect(shown.binary).toBe(true)
    expect(shown.text).toBe('[\n  "\uFFFD"\n]')
  })
})

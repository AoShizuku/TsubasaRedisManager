import { describe, expect, it } from 'vitest'
import { prettyJson } from './redisValue'

/** 去掉格式化加进来的空白之后应当与原文逐字相同：格式化只许动空白。 */
function squash(text: string): string {
  let out = ''
  let inString = false
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]
    if (inString) {
      out += ch
      if (ch === '\\') out += text[++i]
      else if (ch === '"') inString = false
    } else if (ch === '"') {
      inString = true
      out += ch
    } else if (!' \t\n\r'.includes(ch)) {
      out += ch
    }
  }
  return out
}

describe('prettyJson', () => {
  it('keeps the layout of JSON.stringify with a two-space indent for ordinary documents', () => {
    for (const doc of [
      '{"a":1,"b":[true,false,null],"c":{"d":"x"}}',
      '[1,[2,[3]],{"k":[]},{}]',
      '{"nested":{"empty":{},"list":[],"deep":[[{"x":0.5}]]}}',
    ]) {
      expect(prettyJson(doc)).toBe(JSON.stringify(JSON.parse(doc), null, 2))
    }
  })

  it('copies numbers verbatim instead of round-tripping them through doubles', () => {
    const doc = '{"id":9007199254740993,"big":18446744073709551615,"f":1.0,"z":-0.0,"e":1E2,"huge":1e400}'
    const pretty = prettyJson(doc)!
    for (const literal of ['9007199254740993', '18446744073709551615', '1.0', '-0.0', '1E2', '1e400']) {
      expect(pretty).toContain(`: ${literal}`)
    }
  })

  it('keeps duplicate keys and the original key order, integer-like keys included', () => {
    expect(prettyJson('{"b":1,"2":2,"1":3,"b":4}')).toBe('{\n  "b": 1,\n  "2": 2,\n  "1": 3,\n  "b": 4\n}')
  })

  it('leaves escapes and structural characters inside strings untouched', () => {
    const doc = '{"\\u00e9\\n":"a,b:{c}[d] \\"q\\" \\\\","t\\tab":"\\/"}'
    const pretty = prettyJson(doc)!
    expect(squash(pretty)).toBe(doc)
    expect(pretty).toContain('"a,b:{c}[d] \\"q\\" \\\\"')
  })

  it('changes nothing but whitespace, whatever the input spacing', () => {
    const doc = ' {\r\n\t"a" :[ 1 , 2 ,{ } ,[\n] ] , "b":  "x y"  }  '
    const pretty = prettyJson(doc)!
    expect(squash(pretty)).toBe(squash(doc))
    expect(pretty).toBe('{\n  "a": [\n    1,\n    2,\n    {},\n    []\n  ],\n  "b": "x y"\n}')
  })

  it('returns null for text that is not JSON', () => {
    for (const text of ['{a:1}', '{"a":1,}', '[1,2', '', "{'a':1}"]) {
      expect(prettyJson(text)).toBeNull()
    }
  })

  it('formats a bare scalar to itself', () => {
    expect(prettyJson('  12345678901234567890 ')).toBe('12345678901234567890')
    expect(prettyJson('"x"')).toBe('"x"')
  })
})

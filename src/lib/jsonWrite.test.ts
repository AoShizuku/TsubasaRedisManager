import { describe, expect, it } from 'vitest'
import {
  applyObjectKeys,
  buildLayout,
  childRef,
  createTreeState,
  openContainer,
  ROOT_REF,
  setEntry,
  type JsonNodeRow,
  type ObjectContainer,
} from './jsonTree'
import {
  classifyWriteFault,
  containerOfRequest,
  editInitialOf,
  inputOf,
  insertIndexOf,
  stringInitial,
  stringModeBlocked,
  writeActionsOf,
} from './jsonWrite'
import type { JsonEntry, JsonValue, RedisText } from '@/types/ipc'

const text = (value: string): RedisText => ({ text: value, base64: null, totalBytes: null })
const ok = (value: JsonValue): JsonEntry => ({ state: 'ok', value })

describe('insertIndexOf', () => {
  it('之前是这一项的下标，之后是下一个下标，追加是 null', () => {
    expect(insertIndexOf({ kind: 'before', index: 0 })).toBe(0)
    expect(insertIndexOf({ kind: 'before', index: 7 })).toBe(7)
    expect(insertIndexOf({ kind: 'after', index: 7 })).toBe(8)
    expect(insertIndexOf({ kind: 'append' })).toBeNull()
  })
})

describe('inputOf', () => {
  it('两种写法都是 UTF-8 字节的 base64，文本原样，不解析', () => {
    const decode = (base64: string) => new TextDecoder().decode(Uint8Array.from(atob(base64), (c) => c.charCodeAt(0)))
    const json = inputOf('json', '{"n": 12345678901234567890, "f": 1.0}')
    expect(json.kind).toBe('json')
    expect(decode(json.base64)).toBe('{"n": 12345678901234567890, "f": 1.0}')
    const string = inputOf('string', '中"文\n')
    expect(string.kind).toBe('string')
    expect(decode(string.base64)).toBe('中"文\n')
  })
})

describe('classifyWriteFault', () => {
  it('按 code 分流，认不出的一律 other（含 json_not_written）', () => {
    expect(classifyWriteFault('redis.json_key_changed')).toBe('keyGone')
    expect(classifyWriteFault('redis.json_path_exists')).toBe('exists')
    expect(classifyWriteFault('redis.json_path_unaddressable')).toBe('unaddressable')
    expect(classifyWriteFault('redis.json_path_missing')).toBe('targetGone')
    expect(classifyWriteFault('redis.json_node_changed')).toBe('targetGone')
    expect(classifyWriteFault('redis.json_invalid')).toBe('invalid')
    expect(classifyWriteFault('redis.json_not_written')).toBe('other')
    expect(classifyWriteFault('redis.readonly_write_rejected')).toBe('other')
  })
})

describe('editInitialOf', () => {
  it('标量预填服务端的原文（JSON 写法），不经过数值转换', () => {
    expect(editInitialOf({ kind: 'number', literal: '12345678901234567890' })).toEqual({
      kind: 'text',
      mode: 'json',
      text: '12345678901234567890',
      stringBlocked: null,
    })
    expect(editInitialOf({ kind: 'number', literal: '-0.0' })).toMatchObject({ text: '-0.0' })
    expect(editInitialOf({ kind: 'boolean', value: false })).toMatchObject({ mode: 'json', text: 'false' })
    expect(editInitialOf({ kind: 'null' })).toMatchObject({ mode: 'json', text: 'null' })
  })

  it('字符串预填内容（字符串写法）；没取回的先加载；不是 UTF-8 的改不了', () => {
    expect(editInitialOf({ kind: 'string', bytes: 3, value: text('a"b') })).toEqual({
      kind: 'text',
      mode: 'string',
      text: 'a"b',
      stringBlocked: null,
    })
    expect(editInitialOf({ kind: 'string', bytes: 9_000_000, value: null })).toEqual({ kind: 'loadFull' })
    expect(editInitialOf({ kind: 'string', bytes: 1, value: { text: null, base64: '/w==', totalBytes: null } }).kind).toBe(
      'blocked',
    )
    expect(editInitialOf({ kind: 'object', len: 1 }).kind).toBe('blocked')
  })
})

describe('回车符与字符串写法', () => {
  it('内容里有回车符（含 \\r\\n 与单独的 \\r）：改用 JSON 写法预填字面量，字符串写法置灰写明', () => {
    for (const content of ['a\r\nb', 'a\rb', '\r']) {
      const initial = editInitialOf({ kind: 'string', bytes: content.length, value: text(content) })
      expect(initial.kind === 'text' && [initial.mode, initial.text]).toEqual(['json', JSON.stringify(content)])
      expect(initial.kind === 'text' && initial.stringBlocked).toBeTruthy()
    }
    expect(stringModeBlocked('only\nnewlines')).toBeNull()
    expect(stringInitial('x')).toEqual({ kind: 'text', mode: 'string', text: 'x', stringBlocked: null })
  })
})

describe('containerOfRequest', () => {
  it('修改的是父节点里的东西，新增、插入的是容器本身', () => {
    const a = childRef(ROOT_REF, { name: text('a') })
    const item = childRef(a, { index: 3 })
    expect(containerOfRequest({ kind: 'edit', ref: item, value: { kind: 'null' } }).key).toBe(a.key)
    expect(containerOfRequest({ kind: 'edit', ref: ROOT_REF, value: { kind: 'null' } }).key).toBe(ROOT_REF.key)
    expect(containerOfRequest({ kind: 'addField', container: a })).toBe(a)
    expect(containerOfRequest({ kind: 'insert', array: a, place: { kind: 'append' } })).toBe(a)
  })
})

describe('writeActionsOf', () => {
  /** 根是对象 {o:{}, a:[1], s:"x", b:<binary>, n:1, gone, bad}，a 展开 */
  function rows(): Map<string, JsonNodeRow> {
    const state = createTreeState()
    setEntry(state, null, null, ok({ kind: 'object', len: 7 }), 1)
    const root = openContainer(state, ROOT_REF, { kind: 'object', len: 7 }) as ObjectContainer
    const names = ['o', 'a', 's', 'b', 'n', 'gone', 'bad']
    applyObjectKeys(root, { status: 'listed', len: names.length, names: names.map(text) })
    const entries: JsonEntry[] = [
      ok({ kind: 'object', len: 0 }),
      ok({ kind: 'array', len: 1 }),
      ok({ kind: 'string', bytes: 1, value: text('x') }),
      ok({ kind: 'string', bytes: 1, value: { text: null, base64: '/w==', totalBytes: null } }),
      ok({ kind: 'number', literal: '1' }),
      { state: 'missing' },
      { state: 'unaddressable' },
    ]
    names.forEach((name, index) => setEntry(state, '', name, entries[index], 2))
    const a = openContainer(state, childRef(ROOT_REF, { name: text('a') }), { kind: 'array', len: 1 })
    setEntry(state, a.key, 0, ok({ kind: 'number', literal: '1' }), 3)
    const layout = buildLayout(state)
    const out = new Map<string, JsonNodeRow>()
    for (let index = 0; index < layout.count; index += 1) {
      const row = layout.rowAt(index)
      if (row?.kind !== 'node') continue
      const label = !row.step ? '$' : 'index' in row.step ? `a[${row.step.index}]` : (row.step.name.text ?? '')
      out.set(label, row)
    }
    return out
  }

  it('根对象：能新增字段，不能删（删根就是删 key）', () => {
    const actions = writeActionsOf(rows().get('$')!)
    expect(actions.addField).toEqual({ visible: true, blocked: null })
    expect(actions.remove.visible).toBe(false)
    expect(actions.edit.visible).toBe(false)
  })

  it('对象、数组、标量、字符串各有各的入口', () => {
    const all = rows()
    expect(writeActionsOf(all.get('o')!).addField.visible).toBe(true)
    expect(writeActionsOf(all.get('o')!).edit.visible).toBe(false)
    expect(writeActionsOf(all.get('a')!).append.visible).toBe(true)
    expect(writeActionsOf(all.get('a')!).insert.visible).toBe(false)
    expect(writeActionsOf(all.get('a[0]')!).insert.visible).toBe(true)
    expect(writeActionsOf(all.get('a[0]')!).edit).toEqual({ visible: true, blocked: null })
    expect(writeActionsOf(all.get('s')!).edit).toEqual({ visible: true, blocked: null })
    expect(writeActionsOf(all.get('n')!).remove).toEqual({ visible: true, blocked: null })
  })

  it('不是 UTF-8 的字符串：修改置灰写明；已不在的：没有写入口；拼不成路径的：修改与删除置灰写明', () => {
    const all = rows()
    expect(writeActionsOf(all.get('b')!).edit.blocked).toBeTruthy()
    expect(writeActionsOf(all.get('b')!).remove.blocked).toBeNull()
    const gone = writeActionsOf(all.get('gone')!)
    expect([gone.edit.visible, gone.remove.visible, gone.addField.visible]).toEqual([false, false, false])
    const bad = writeActionsOf(all.get('bad')!)
    expect(bad.edit.visible && bad.edit.blocked).toBeTruthy()
    expect(bad.remove.visible && bad.remove.blocked).toBeTruthy()
  })
})

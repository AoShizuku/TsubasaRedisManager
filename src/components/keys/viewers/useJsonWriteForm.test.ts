import { beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import * as redis from '@/api/redis'
import { AppFault } from '@/api/invoke'
import { childRef, ROOT_REF } from '@/lib/jsonTree'
import type { JsonWriteRequest } from '@/lib/jsonWrite'
import { textKeyId } from '@/lib/redisKey'
import type { RedisText } from '@/types/ipc'
import { useJsonWriteForm } from './useJsonWriteForm'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/api/redis', () => ({
  addJsonField: vi.fn(),
  getFullValue: vi.fn(),
  insertJsonArrayItem: vi.fn(),
  setJsonValue: vi.fn(),
}))

const text = (value: string): RedisText => ({ text: value, base64: null, totalBytes: null })
const fault = (code: string, args?: Record<string, string | number>) =>
  new AppFault({ code, message: code, detail: null, recoverable: true, args })
const KEY = textKeyId('doc')
const b64 = (value: string) => btoa(String.fromCharCode(...new TextEncoder().encode(value)))

function setup(request: JsonWriteRequest) {
  const scope = effectScope()
  const form = scope.run(() => useJsonWriteForm({ sessionId: 's', keyName: KEY, request }))!
  return { form, scope }
}

const list = childRef(ROOT_REF, { name: text('list') })
const item = childRef(list, { index: 3 })

describe('useJsonWriteForm', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
  })

  it('修改标量：预填原文，JSON 写法的文本原样发出（不解析、不改写数字）', async () => {
    const { form, scope } = setup({ kind: 'edit', ref: item, value: { kind: 'number', literal: '1.0' } })
    await form.prepare()
    expect([form.mode.value, form.text.value]).toEqual(['json', '1.0'])
    form.text.value = '{ "big": 12345678901234567890 }'
    vi.mocked(redis.setJsonValue).mockResolvedValueOnce(undefined)
    expect(await form.submit()).toEqual({ kind: 'edit', ref: item })
    expect(redis.setJsonValue).toHaveBeenCalledWith('s', KEY, item.path, {
      kind: 'json',
      base64: b64('{ "big": 12345678901234567890 }'),
    })
    scope.stop()
  })

  it('修改字符串：预填内容，按字符串写法发出', async () => {
    const { form, scope } = setup({
      kind: 'edit',
      ref: item,
      value: { kind: 'string', bytes: 3, value: text('a"b') },
    })
    await form.prepare()
    expect([form.mode.value, form.text.value]).toEqual(['string', 'a"b'])
    form.text.value = '中\n'
    vi.mocked(redis.setJsonValue).mockResolvedValueOnce(undefined)
    await form.submit()
    expect(redis.setJsonValue).toHaveBeenCalledWith('s', KEY, item.path, { kind: 'string', base64: b64('中\n') })
    scope.stop()
  })

  it('没随窗口取回的字符串先加载完整值；截断的、不是 UTF-8 的改不了', async () => {
    const value = { kind: 'string' as const, bytes: 9_000_000, value: null }
    vi.mocked(redis.getFullValue).mockResolvedValueOnce(text('full'))
    const first = setup({ kind: 'edit', ref: item, value })
    await first.form.prepare()
    expect(redis.getFullValue).toHaveBeenCalledWith('s', { kind: 'json', keyBase64: b64('doc'), path: item.path })
    expect([first.form.text.value, first.form.blocked.value, first.form.canSubmit.value]).toEqual(['full', null, true])
    first.scope.stop()

    vi.mocked(redis.getFullValue).mockResolvedValueOnce({ text: 'part', base64: null, totalBytes: 9_000_000 })
    const second = setup({ kind: 'edit', ref: item, value })
    await second.form.prepare()
    expect(second.form.blocked.value).toBeTruthy()
    expect(second.form.canSubmit.value).toBe(false)
    second.scope.stop()

    vi.mocked(redis.getFullValue).mockResolvedValueOnce({ text: null, base64: '/w==', totalBytes: null })
    const third = setup({ kind: 'edit', ref: item, value })
    await third.form.prepare()
    expect(third.form.blocked.value).toBeTruthy()
    third.scope.stop()
  })

  it('新增字段：名字按 UTF-8 字节传，结果里带上名字', async () => {
    const { form, scope } = setup({ kind: 'addField', container: list })
    form.name.value = ' 中 '
    form.mode.value = 'string'
    form.text.value = ''
    expect(form.canSubmit.value).toBe(true)
    vi.mocked(redis.addJsonField).mockResolvedValueOnce(undefined)
    expect(await form.submit()).toEqual({ kind: 'addField', container: list, name: text(' 中 ') })
    expect(redis.addJsonField).toHaveBeenCalledWith('s', KEY, list.path, b64(' 中 '), { kind: 'string', base64: '' })
    scope.stop()
  })

  it('插入：之前 / 之后 / 追加换算成后端的下标', async () => {
    vi.mocked(redis.insertJsonArrayItem).mockResolvedValue(undefined)
    for (const [place, index] of [
      [{ kind: 'before', index: 3 }, 3],
      [{ kind: 'after', index: 3 }, 4],
      [{ kind: 'append' }, null],
    ] as const) {
      const { form, scope } = setup({ kind: 'insert', array: list, place })
      form.text.value = 'null'
      expect(await form.submit()).toEqual({ kind: 'insert', array: list, index })
      expect(redis.insertJsonArrayItem).toHaveBeenLastCalledWith('s', KEY, list.path, index, {
        kind: 'json',
        base64: b64('null'),
      })
      scope.stop()
    }
  })

  it('JSON 写法空着不能交；提交中不能再交', async () => {
    const { form, scope } = setup({ kind: 'insert', array: list, place: { kind: 'append' } })
    form.text.value = '   '
    expect(form.canSubmit.value).toBe(false)
    form.text.value = '1'
    let finish: () => void = () => {}
    vi.mocked(redis.insertJsonArrayItem).mockReturnValueOnce(new Promise<void>((resolve) => (finish = resolve)))
    const pending = form.submit()
    expect(form.canSubmit.value).toBe(false)
    expect(await form.submit()).toBeNull()
    finish()
    await pending
    expect(redis.insertJsonArrayItem).toHaveBeenCalledTimes(1)
    scope.stop()
  })

  it('失败的分流：输入都留着；json_invalid 的字节列换算成文本框的位置', async () => {
    const { form, scope } = setup({ kind: 'addField', container: list })
    form.name.value = 'n'
    form.text.value = '{\n  "中": x\n}'
    const cases: Array<[AppFault, string]> = [
      [fault('redis.json_path_exists'), 'exists'],
      [fault('redis.json_path_unaddressable'), 'unaddressable'],
      [fault('redis.json_path_missing'), 'targetGone'],
      [fault('redis.json_node_changed'), 'targetGone'],
      [fault('redis.json_not_written'), 'other'],
      [fault('redis.json_key_changed'), 'keyGone'],
    ]
    for (const [error, kind] of cases) {
      vi.mocked(redis.addJsonField).mockRejectedValueOnce(error)
      expect(await form.submit()).toBeNull()
      expect(form.problem.value?.kind).toBe(kind)
      expect(form.problem.value?.position).toBeNull()
    }
    expect([form.name.value, form.text.value]).toEqual(['n', '{\n  "中": x\n}'])

    vi.mocked(redis.addJsonField).mockRejectedValueOnce(fault('redis.json_invalid', { reason: 'syntax', line: 2, column: 9 }))
    await form.submit()
    expect(form.problem.value).toMatchObject({ kind: 'invalid', position: { line: 2, column: 7 } })
    scope.stop()
  })
})

describe('useJsonWriteForm：回车符', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
  })

  it('要改的字符串里有回车符：改用 JSON 写法预填字面量，切不回字符串写法', async () => {
    const { form, scope } = setup({
      kind: 'edit',
      ref: item,
      value: { kind: 'string', bytes: 4, value: text('a\r\nb') },
    })
    await form.prepare()
    expect([form.mode.value, form.text.value]).toEqual(['json', '"a\\r\\nb"'])
    expect(form.stringBlocked.value).toBeTruthy()
    form.setMode('string')
    expect(form.mode.value).toBe('json')
    vi.mocked(redis.setJsonValue).mockResolvedValueOnce(undefined)
    await form.submit()
    expect(redis.setJsonValue).toHaveBeenCalledWith('s', KEY, item.path, { kind: 'json', base64: b64('"a\\r\\nb"') })
    scope.stop()
  })

  it('加载完整值之后发现有回车符：同样改用 JSON 写法', async () => {
    vi.mocked(redis.getFullValue).mockResolvedValueOnce(text('x\ry'))
    const { form, scope } = setup({ kind: 'edit', ref: item, value: { kind: 'string', bytes: 9_000_000, value: null } })
    await form.prepare()
    expect([form.mode.value, form.text.value, Boolean(form.stringBlocked.value)]).toEqual(['json', '"x\\ry"', true])
    scope.stop()
  })

  it('字符串写法下粘贴了带回车符的内容：记下来；JSON 写法不管', () => {
    const { form, scope } = setup({ kind: 'insert', array: list, place: { kind: 'append' } })
    form.notePaste('a\r\nb')
    expect(form.crPasted.value).toBe(false)
    form.setMode('string')
    form.notePaste('plain')
    expect(form.crPasted.value).toBe(false)
    form.notePaste('a\rb')
    expect(form.crPasted.value).toBe(true)
    form.setMode('json')
    expect(form.crPasted.value).toBe(false)
    scope.stop()
  })
})

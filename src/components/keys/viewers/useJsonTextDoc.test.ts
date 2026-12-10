import { beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import * as redis from '@/api/redis'
import { AppFault } from '@/api/invoke'
import { textKeyId } from '@/lib/redisKey'
import { useSettingsStore } from '@/stores/settings'
import { useUiStore } from '@/stores/ui'
import type { JsonSegment, RedisText } from '@/types/ipc'
import { useJsonTextDoc } from './useJsonTextDoc'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/api/redis', () => ({
  getJsonText: vi.fn(),
  getJsonTextBudget: vi.fn(),
  setJsonValue: vi.fn(),
}))

/* 设置 store 在创建时就摸 localStorage 与 document（同 stores/sessions.test.ts），给最小桩 */
vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {} })
vi.stubGlobal('document', {
  documentElement: { dataset: {}, style: { setProperty: () => {} } },
})

const text = (value: string): RedisText => ({ text: value, base64: null, totalBytes: null })
const fault = (code: string, args?: Record<string, string | number>) =>
  new AppFault({ code, message: code, detail: null, recoverable: true, args })
const KEY = textKeyId('doc')

function setup(path: JsonSegment[] = []) {
  const scope = effectScope()
  const onVanished = vi.fn()
  const doc = scope.run(() => useJsonTextDoc({ sessionId: 's', keyName: KEY, path, onVanished }))!
  return { doc, scope, onVanished }
}

describe('useJsonTextDoc', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
  })

  it('读取按「打开时格式化」排版，只动空白：大整数、1.0、-0.0、键的写法原样', async () => {
    const raw = '{"big":12345678901234567890,"f":1.0,"z":-0.0,"caf\\u00e9":"x"}'
    vi.mocked(redis.getJsonText).mockResolvedValue(text(raw))
    useSettingsStore().state.formatJsonOnOpen = true
    const { doc, scope } = setup()
    await doc.open()
    expect(redis.getJsonText).toHaveBeenCalledWith('s', KEY, [])
    expect(doc.text.value).toBe(
      '{\n  "big": 12345678901234567890,\n  "f": 1.0,\n  "z": -0.0,\n  "caf\\u00e9": "x"\n}',
    )
    expect(doc.dirty.value).toBe(false)
    expect(doc.contentTick.value).toBe(1)

    useSettingsStore().state.formatJsonOnOpen = false
    await doc.open()
    expect(doc.text.value).toBe(raw)
    scope.stop()
  })

  it('改了就是草稿，改回去就不是', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValue(text('{"a":1}'))
    useSettingsStore().state.formatJsonOnOpen = false
    const { doc, scope } = setup()
    await doc.open()
    doc.text.value = '{"a":2}'
    expect(doc.dirty.value).toBe(true)
    doc.text.value = '{"a":1}'
    expect(doc.dirty.value).toBe(false)
    scope.stop()
  })

  it('原文含非 UTF-8：按 UTF-8 显示、标成二进制（调用方据此只读）', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValue({ text: null, base64: btoa('{"a":"\xff"}'), totalBytes: null })
    useSettingsStore().state.formatJsonOnOpen = false
    const { doc, scope } = setup()
    await doc.open()
    expect(doc.binary.value).toBe(true)
    expect(doc.text.value).toBe('{"a":"�"}')
    scope.stop()
  })

  it('预检超限：不发 GET；估计拿不到时照样读', async () => {
    vi.mocked(redis.getJsonTextBudget).mockResolvedValueOnce({ memory: 9_000_000, limit: 8_388_608, blocked: true })
    const path = [{ name: 'YQ==' }]
    const { doc, scope } = setup(path)
    await doc.open(true)
    expect(redis.getJsonTextBudget).toHaveBeenCalledWith('s', KEY, path)
    expect(redis.getJsonText).not.toHaveBeenCalled()
    expect(doc.status.value).toEqual({ status: 'blocked', memory: 9_000_000, limit: 8_388_608 })

    vi.mocked(redis.getJsonTextBudget).mockResolvedValueOnce({ memory: null, limit: 8_388_608, blocked: false })
    vi.mocked(redis.getJsonText).mockResolvedValueOnce(text('[1]'))
    await doc.open(true)
    expect(doc.status.value.status).toBe('ready')
    scope.stop()
  })

  it('取回后复核超限：就地说明，标出 tooLarge 以便引导到树', async () => {
    vi.mocked(redis.getJsonText).mockRejectedValue(fault('redis.json_text_too_large', { limitMib: 8 }))
    const { doc, scope, onVanished } = setup()
    await doc.open()
    expect(doc.status.value).toMatchObject({ status: 'error', tooLarge: true })
    expect(onVanished).not.toHaveBeenCalled()
    scope.stop()
  })

  it('读的时候 key 已不在或已不是 JSON：直接发 vanished', async () => {
    vi.mocked(redis.getJsonText).mockRejectedValueOnce(fault('redis.json_key_changed'))
    const { doc, scope, onVanished } = setup()
    await doc.open()
    expect(onVanished).toHaveBeenCalledTimes(1)
    scope.stop()
  })

  it('保存的时候 key 已不在：先不发 vanished，草稿留着，可以复制，确认之后再发', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValueOnce(text('{}'))
    useSettingsStore().state.formatJsonOnOpen = false
    const { doc, scope, onVanished } = setup()
    await doc.open()
    doc.text.value = '{"draft":true}'
    vi.mocked(redis.setJsonValue).mockRejectedValueOnce(fault('redis.json_key_changed'))
    expect(await doc.save()).toBe(false)
    expect(onVanished).not.toHaveBeenCalled()
    expect(doc.problem.value?.keyGone).toBe(true)
    expect(doc.text.value).toBe('{"draft":true}')
    expect(doc.dirty.value).toBe(true)

    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(globalThis.navigator, 'clipboard', { value: { writeText }, configurable: true })
    const notify = vi.spyOn(useUiStore(), 'notify').mockImplementation(() => {})
    await doc.copyDraft()
    expect(writeText).toHaveBeenCalledWith('{"draft":true}')
    expect(notify).toHaveBeenCalledWith('ok', expect.any(String))

    doc.confirmVanished()
    expect(onVanished).toHaveBeenCalledTimes(1)
    scope.stop()
  })

  it('别的保存错误不是 keyGone', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValueOnce(text('{}'))
    const { doc, scope } = setup()
    await doc.open()
    doc.text.value = '{"a":1}'
    vi.mocked(redis.setJsonValue).mockRejectedValueOnce(fault('redis.json_not_written'))
    await doc.save()
    expect(doc.problem.value?.keyGone).toBe(false)
    scope.stop()
  })

  it('保存中与读取中都算忙：编辑器只读，格式化与保存置灰', async () => {
    let finishRead: (value: RedisText) => void = () => {}
    vi.mocked(redis.getJsonText).mockReturnValueOnce(new Promise((resolve) => (finishRead = resolve)))
    useSettingsStore().state.formatJsonOnOpen = false
    const { doc, scope } = setup()
    const reading = doc.open()
    expect(doc.busy.value).toBe(true)
    finishRead(text('{}'))
    await reading
    expect(doc.busy.value).toBe(false)

    doc.text.value = '{"a":1}'
    let finishWrite: () => void = () => {}
    vi.mocked(redis.setJsonValue).mockReturnValueOnce(new Promise<void>((resolve) => (finishWrite = resolve)))
    const saving = doc.save()
    expect(doc.busy.value).toBe(true)
    finishWrite()
    await saving
    expect(doc.busy.value).toBe(false)
    scope.stop()
  })

  it('保存成功后：没有新改动就读回服务端存的样子', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValueOnce(text('{}')).mockResolvedValueOnce(text('{"z":0.0}'))
    vi.mocked(redis.setJsonValue).mockResolvedValue(undefined)
    useSettingsStore().state.formatJsonOnOpen = false
    const { doc, scope } = setup()
    await doc.open()
    doc.text.value = '{"z":-0.0}'
    expect(await doc.save()).toBe(true)
    await doc.settleAfterSave()
    expect(redis.getJsonText).toHaveBeenCalledTimes(2)
    expect(doc.text.value).toBe('{"z":0.0}')
    expect(doc.dirty.value).toBe(false)
    scope.stop()
  })

  it('保存成功后：保存期间又改了就不读回、不冲掉，只标过时', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValueOnce(text('{}'))
    useSettingsStore().state.formatJsonOnOpen = false
    const { doc, scope } = setup()
    await doc.open()
    doc.text.value = '{"a":1}'
    let finishWrite: () => void = () => {}
    vi.mocked(redis.setJsonValue).mockReturnValueOnce(new Promise<void>((resolve) => (finishWrite = resolve)))
    const saving = doc.save()
    // 编辑器在保存期间是只读的；这里模拟万一还是改了（比如格式化在保存前一刻排进了队列）
    doc.text.value = '{"a":1,"b":2}'
    finishWrite()
    expect(await saving).toBe(true)
    await doc.settleAfterSave()
    expect(redis.getJsonText).toHaveBeenCalledTimes(1)
    expect(doc.text.value).toBe('{"a":1,"b":2}')
    expect(doc.dirty.value).toBe(true)
    expect(doc.stale.value).toBe(true)
    // 发出去的那份才是新的基准
    doc.text.value = '{"a":1}'
    expect(doc.dirty.value).toBe(false)
    scope.stop()
  })

  it('保存：编辑器里的文本按 UTF-8 编成 base64 原样发出；成功后不再是草稿', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValue(text('{}'))
    vi.mocked(redis.setJsonValue).mockResolvedValue(undefined)
    const { doc, scope } = setup([{ index: 2 }])
    await doc.open()
    doc.text.value = '{"中":1.0}'
    expect(await doc.save()).toBe(true)
    const bytes = new TextEncoder().encode('{"中":1.0}')
    expect(redis.setJsonValue).toHaveBeenCalledWith('s', KEY, [{ index: 2 }], {
      kind: 'json',
      base64: btoa(String.fromCharCode(...bytes)),
    })
    expect(doc.dirty.value).toBe(false)
    expect(doc.problem.value).toBeNull()
    scope.stop()
  })

  it('json_invalid：原因留在编辑器旁边，字节列换算成编辑器的列', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValue(text('{}'))
    const { doc, scope } = setup()
    await doc.open()
    // 第 2 行 `  "中": x`，x 在第 9 个字节（"中" 占 3 个字节），编辑器里是第 7 列
    doc.text.value = '{\n  "中": x\n}'
    vi.mocked(redis.setJsonValue).mockRejectedValueOnce(
      fault('redis.json_invalid', { reason: 'syntax', line: 2, column: 9 }),
    )
    expect(await doc.save()).toBe(false)
    expect(doc.problem.value?.position).toEqual({ line: 2, column: 7 })
    expect(doc.problem.value?.message).toContain('第 2 行第 9 列')
    expect(doc.dirty.value).toBe(true)

    // 没有位置的错误不标位置
    vi.mocked(redis.setJsonValue).mockRejectedValueOnce(fault('redis.json_root_write_unavailable'))
    await doc.save()
    expect(doc.problem.value?.position).toBeNull()
    scope.stop()
  })

  it('过时了：没有草稿就重读，有草稿就留着', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValue(text('{"a":1}'))
    useSettingsStore().state.formatJsonOnOpen = false
    const { doc, scope } = setup()
    await doc.ensureLoaded()
    await doc.ensureLoaded()
    expect(redis.getJsonText).toHaveBeenCalledTimes(1)

    doc.markStale()
    await doc.ensureLoaded()
    expect(redis.getJsonText).toHaveBeenCalledTimes(2)
    expect(doc.stale.value).toBe(false)

    doc.text.value = '{"a":9}'
    doc.markStale()
    await doc.ensureLoaded()
    expect(redis.getJsonText).toHaveBeenCalledTimes(2)
    expect(doc.text.value).toBe('{"a":9}')
    expect(doc.stale.value).toBe(true)
    scope.stop()
  })

  it('先发的读取后到：丢弃', async () => {
    let resolveOld: (value: RedisText) => void = () => {}
    vi.mocked(redis.getJsonText)
      .mockReturnValueOnce(new Promise((resolve) => (resolveOld = resolve)))
      .mockResolvedValueOnce(text('"new"'))
    useSettingsStore().state.formatJsonOnOpen = false
    const { doc, scope } = setup()
    const first = doc.open()
    await doc.open()
    resolveOld(text('"old"'))
    await first
    expect(doc.text.value).toBe('"new"')
    scope.stop()
  })

  it('定位顶层字段的键：在此刻的文本（含草稿）里找', async () => {
    vi.mocked(redis.getJsonText).mockResolvedValue(text('{"x":{"@type":1},"@type":2}'))
    useSettingsStore().state.formatJsonOnOpen = true
    const { doc, scope } = setup()
    await doc.open()
    expect(doc.revealKey(text('@type'))).toBe(true)
    expect(doc.focusRange.value).toEqual({ start: { line: 5, column: 3 }, end: { line: 5, column: 10 } })
    expect(doc.revealKey(text('nope'))).toBe(false)
    scope.stop()
  })
})

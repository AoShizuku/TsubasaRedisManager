import { beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import * as redis from '@/api/redis'
import { AppFault } from '@/api/invoke'
import { childRef, ROOT_REF } from '@/lib/jsonTree'
import { textKeyId } from '@/lib/redisKey'
import { useSettingsStore } from '@/stores/settings'
import type { RedisText } from '@/types/ipc'
import { useJsonQuery } from './useJsonQuery'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/api/redis', () => ({
  queryJson: vi.fn(),
  jsonDisplayPath: vi.fn(),
}))

/* 设置 store 在创建时就摸 localStorage 与 document（同 stores/sessions.test.ts），给最小桩 */
vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {} })
vi.stubGlobal('document', {
  documentElement: { dataset: {}, style: { setProperty: () => {} } },
})

const text = (value: string): RedisText => ({ text: value, base64: null, totalBytes: null })
const KEY = textKeyId('doc')

function setup() {
  const scope = effectScope()
  const onVanished = vi.fn()
  const query = scope.run(() => useJsonQuery({ sessionId: 's', keyName: KEY, onVanished }))!
  return { query, scope, onVanished }
}

describe('useJsonQuery', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
  })

  it('输入框里的路径原样发出：不修剪、不转义、不补全', async () => {
    vi.mocked(redis.queryJson).mockResolvedValue(text('[]'))
    const { query, scope } = setup()
    for (const path of ['$..price', " $['a b'][?(@.x>1)] ", '.legacy', "$['中文\\'']", '$[*]']) {
      query.input.value = path
      await query.run()
      expect(redis.queryJson).toHaveBeenLastCalledWith('s', KEY, path)
    }
    scope.stop()
  })

  it('空白的路径不发', async () => {
    const { query, scope } = setup()
    query.input.value = '   '
    expect(query.canRun.value).toBe(false)
    await query.run()
    expect(redis.queryJson).not.toHaveBeenCalled()
    scope.stop()
  })

  it('结果按「打开时格式化」排版，交给只读编辑器；结果标着执行时的路径', async () => {
    useSettingsStore().state.formatJsonOnOpen = true
    vi.mocked(redis.queryJson).mockResolvedValueOnce(text('[1.0,12345678901234567890]'))
    const { query, scope } = setup()
    query.input.value = '$..n'
    await query.run()
    expect(query.status.value).toEqual({ status: 'done' })
    expect(query.result.value).toMatchObject({ path: '$..n', truncated: null, binary: false })
    expect(query.editor.text.value).toBe('[\n  1.0,\n  12345678901234567890\n]')
    expect(query.editor.status.value).toEqual({ status: 'ready' })
    expect(query.editor.contentTick.value).toBe(1)
    // 之后再改输入框，结果仍标着执行时的那条
    query.input.value = '$..other'
    expect(query.result.value?.path).toBe('$..n')
    scope.stop()
  })

  it('截断的结果不排版，写明字节数', async () => {
    useSettingsStore().state.formatJsonOnOpen = true
    vi.mocked(redis.queryJson).mockResolvedValueOnce({ text: '[{"a":1},{"b"', base64: null, totalBytes: 20_000_000 })
    const { query, scope } = setup()
    query.input.value = '$'
    await query.run()
    expect(query.result.value?.truncated).toEqual({ shown: 13, total: 20_000_000 })
    expect(query.editor.text.value).toBe('[{"a":1},{"b"')
    scope.stop()
  })

  it('语法错误：写明服务端原文；key 没了：发 vanished', async () => {
    const { query, scope, onVanished } = setup()
    query.input.value = '$[['
    vi.mocked(redis.queryJson).mockRejectedValueOnce(
      new AppFault({ code: 'redis.command_failed', message: 'command failed', detail: 'ERR invalid path', recoverable: true }),
    )
    await query.run()
    expect(query.status.value.status).toBe('error')
    expect(query.status.value.status === 'error' && query.status.value.message).toContain('ERR invalid path')
    expect(onVanished).not.toHaveBeenCalled()

    vi.mocked(redis.queryJson).mockRejectedValueOnce(
      new AppFault({ code: 'redis.json_key_changed', message: 'gone', detail: null, recoverable: true }),
    )
    await query.run()
    expect(onVanished).toHaveBeenCalledTimes(1)
    scope.stop()
  })

  it('先发的查询后到：丢掉，只认最后一次', async () => {
    useSettingsStore().state.formatJsonOnOpen = false
    let finishOld: (value: RedisText) => void = () => {}
    vi.mocked(redis.queryJson)
      .mockReturnValueOnce(new Promise((resolve) => (finishOld = resolve)))
      .mockResolvedValueOnce(text('["new"]'))
    const { query, scope } = setup()
    query.input.value = '$.old'
    const first = query.run()
    query.input.value = '$.new'
    await query.run()
    finishOld(text('["old"]'))
    await first
    expect(query.result.value?.path).toBe('$.new')
    expect(query.editor.text.value).toBe('["new"]')
    scope.stop()
  })

  it('用节点的路径作为起点：文本来自后端，填进输入框，不自动执行', async () => {
    vi.mocked(redis.jsonDisplayPath).mockResolvedValueOnce("$.a['b c'][2]")
    const { query, scope } = setup()
    const node = childRef(childRef(childRef(ROOT_REF, { name: text('a') }), { name: text('b c') }), { index: 2 })
    await query.startFrom(node)
    expect(redis.jsonDisplayPath).toHaveBeenCalledWith(node.path)
    expect(query.input.value).toBe("$.a['b c'][2]")
    expect(redis.queryJson).not.toHaveBeenCalled()
    scope.stop()
  })

  it('文档改过之后结果标成过时，重新执行就清掉；还没有结果时不标', async () => {
    vi.mocked(redis.queryJson).mockResolvedValue(text('[]'))
    const { query, scope } = setup()
    query.markStale()
    expect(query.stale.value).toBe(false)
    query.input.value = '$'
    await query.run()
    query.markStale()
    expect(query.stale.value).toBe(true)
    await query.run()
    expect(query.stale.value).toBe(false)
    scope.stop()
  })
})

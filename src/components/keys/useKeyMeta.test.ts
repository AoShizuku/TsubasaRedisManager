import { beforeEach, describe, expect, it, vi } from 'vitest'
import * as redis from '@/api/redis'
import { textKeyId } from '@/lib/redisKey'
import { textValue } from '@/lib/redisText'
import type { KeyMeta } from '@/types/ipc'
import { useKeyMeta } from './useKeyMeta'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/api/redis', () => ({ getKeyMeta: vi.fn() }))

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function meta(ttl: number): KeyMeta {
  return { key: textValue('k'), keyType: 'string', ttl, size: 1, encoding: null, memory: null, slot: null, hll: null, json: null }
}

describe('useKeyMeta.refresh 的乱序响应', () => {
  beforeEach(() => {
    vi.resetAllMocks()
  })

  it('先发的响应后到：丢弃，读数留在最后一次请求的结果上', async () => {
    const first = deferred<KeyMeta>()
    const second = deferred<KeyMeta>()
    vi.mocked(redis.getKeyMeta).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)

    const state = useKeyMeta('s', textKeyId('k'))
    const a = state.refresh()
    const b = state.refresh()

    second.resolve(meta(-1))
    await b
    expect(state.ttl.value).toBe(-1)
    expect(state.loading.value).toBe(false)

    // 别处 PERSIST 之前发出的那次才回来 —— 不许把 chip 打回倒数
    first.resolve(meta(120))
    await a
    expect(state.ttl.value).toBe(-1)
  })

  it('先发的请求后到的失败同样丢弃，不写 error', async () => {
    const first = deferred<KeyMeta>()
    vi.mocked(redis.getKeyMeta).mockReturnValueOnce(first.promise).mockResolvedValueOnce(meta(-2))

    const state = useKeyMeta('s', textKeyId('k'))
    const a = state.refresh()
    await state.refresh()
    expect(state.missing.value).toBe(true)

    first.reject({ code: 'IO', message: 'boom', detail: null, recoverable: true })
    await a
    expect(state.error.value).toBeNull()
    expect(state.missing.value).toBe(true)
  })
})

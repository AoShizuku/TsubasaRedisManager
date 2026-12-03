import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'
import { useTtlCountdown } from './ttl'

/* node 环境没有 window；倒计时只用到它的定时器，转给（被假定时器接管的）全局即可。
   performance 也要一起假掉 —— 倒计时按单调时钟算经过的秒数。 */
vi.stubGlobal('window', globalThis)

beforeEach(() => {
  vi.useFakeTimers({
    toFake: ['setInterval', 'clearInterval', 'setTimeout', 'clearTimeout', 'performance'],
  })
})

afterEach(() => {
  vi.useRealTimers()
})

function mount(initial: number | null) {
  const scope = effectScope()
  const source = ref<number | null>(initial)
  const onExpire = vi.fn()
  const { remaining } = scope.run(() => useTtlCountdown(source, onExpire))!
  return { scope, source, onExpire, remaining }
}

describe('useTtlCountdown', () => {
  it('本地递减，归零时通知一次，之后不再走', () => {
    const { remaining, onExpire } = mount(3)
    expect(remaining.value).toBe(3)

    vi.advanceTimersByTime(2000)
    expect(remaining.value).toBe(1)
    expect(onExpire).not.toHaveBeenCalled()

    vi.advanceTimersByTime(1000)
    expect(remaining.value).toBe(0)
    expect(onExpire).toHaveBeenCalledTimes(1)

    vi.advanceTimersByTime(5000)
    expect(onExpire).toHaveBeenCalledTimes(1)
  })

  it('服务端报 0：key 还在但剩不到 500ms，不会再倒数，立刻通知', () => {
    const { onExpire } = mount(0)
    expect(onExpire).toHaveBeenCalledTimes(1)
  })

  it('-1 / -2 / 未知是静态的，不通知', () => {
    for (const value of [-1, -2, null]) {
      const { onExpire } = mount(value)
      vi.advanceTimersByTime(10_000)
      expect(onExpire).not.toHaveBeenCalled()
    }
  })

  it('重同步拿到新值：从新值重起，旧的倒数不再触发', async () => {
    const { source, remaining, onExpire } = mount(3)
    vi.advanceTimersByTime(2400)

    source.value = 10
    await nextTick()
    // 新值进来的那一刻就是新基准，不能残留上一轮的经过时间
    expect(remaining.value).toBe(10)

    vi.advanceTimersByTime(3000)
    expect(remaining.value).toBe(7)
    expect(onExpire).not.toHaveBeenCalled()
  })

  it('作用域销毁后定时器停掉', () => {
    const { scope, onExpire } = mount(2)
    scope.stop()
    vi.advanceTimersByTime(5000)
    expect(onExpire).not.toHaveBeenCalled()
  })
})

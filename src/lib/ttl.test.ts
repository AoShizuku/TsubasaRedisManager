import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'
import { toDateTimeLocalValue } from './format'
import {
  hashFieldTtlCommandFor,
  ttlCommandFor,
  ttlDraftProblem,
  useTtlCountdown,
  useTtlDraft,
  type TtlDraft,
} from './ttl'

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

describe('ttlCommandFor / hashFieldTtlCommandFor', () => {
  const at = Date.UTC(2026, 6, 26, 10, 21, 20, 500)

  it('key 级预览不变：条件 flag 跟在数值后，PERSIST 不带 flag', () => {
    expect(ttlCommandFor('relative', 'k', 60, at, 'gt')).toEqual({ value: 60, preview: 'EXPIRE k 60 GT' })
    expect(ttlCommandFor('absolute', 'k', 60, at).preview).toBe(`EXPIREAT k ${Math.floor(at / 1000)}`)
    expect(ttlCommandFor('persist', 'k', 60, at, 'nx')).toEqual({ value: null, preview: 'PERSIST k' })
  })

  it('字段版本：H 前缀，条件在 FIELDS 之前', () => {
    expect(hashFieldTtlCommandFor('relative', 'user:1', ['name'], 3600, at)).toEqual({
      value: 3600,
      preview: 'HEXPIRE user:1 3600 FIELDS 1 name',
    })
    expect(hashFieldTtlCommandFor('relative', 'user:1', ['a', 'b'], 60, at, 'nx').preview).toBe(
      'HEXPIRE user:1 60 NX FIELDS 2 a b',
    )
    const unix = Math.floor(at / 1000)
    expect(hashFieldTtlCommandFor('absolute', 'h', ['f'], 1, at, 'lt')).toEqual({
      value: unix,
      preview: `HEXPIREAT h ${unix} LT FIELDS 1 f`,
    })
  })

  it('HPERSIST 不带条件', () => {
    expect(hashFieldTtlCommandFor('persist', 'h', ['f'], 1, at, 'gt')).toEqual({
      value: null,
      preview: 'HPERSIST h FIELDS 1 f',
    })
  })

  it('字段多于 3 个只列前 3 个，个数照实写', () => {
    expect(hashFieldTtlCommandFor('persist', 'h', ['a', 'b', 'c', 'd', 'e'], 1, at).preview).toBe(
      'HPERSIST h FIELDS 5 a b c …',
    )
  })
})

describe('ttlDraftProblem / useTtlDraft', () => {
  const now = Date.UTC(2026, 11, 4, 2, 0, 0)
  const base: TtlDraft = { mode: 'relative', amount: 60, unit: 1, absolute: '2026-12-05T10:00' }

  it('相对：清空数值框（v-model.number 给的是空串）不能被当成 1 秒', () => {
    const cleared = { ...base, amount: '' as unknown as number }
    expect(ttlDraftProblem(cleared, now)).toBe('过期时间至少 1 秒')
    expect(ttlDraftProblem({ ...base, amount: 0 }, now)).not.toBeNull()
    expect(ttlDraftProblem({ ...base, amount: 0.5 }, now)).not.toBeNull()
    expect(ttlDraftProblem({ ...base, amount: Number.NaN }, now)).not.toBeNull()
    expect(ttlDraftProblem({ ...base, amount: 1 }, now)).toBeNull()
    // 0.5 分 = 30 秒，合法
    expect(ttlDraftProblem({ ...base, amount: 0.5, unit: 60 }, now)).toBeNull()
  })

  it('绝对：过去或解析不了的时刻不行', () => {
    const past = { ...base, mode: 'absolute' as const, absolute: '2020-01-01T00:00' }
    expect(ttlDraftProblem(past, now)).toBe('绝对时刻必须晚于当前时间')
    expect(ttlDraftProblem({ ...past, absolute: '' }, now)).not.toBeNull()
    expect(ttlDraftProblem({ ...past, absolute: '2999-01-01T00:00' }, now)).toBeNull()
  })

  it('不过期永远没问题', () => {
    expect(ttlDraftProblem({ ...base, mode: 'persist', amount: '' as unknown as number }, now)).toBeNull()
  })

  it('上限只在传了 maxUnix 时生效（Hash 字段），两种模式都按结果时刻算', () => {
    const max = Math.floor(now / 1000) + 100
    expect(ttlDraftProblem({ ...base, amount: 100 }, now, max)).toBeNull()
    expect(ttlDraftProblem({ ...base, amount: 101 }, now, max)).toBe('过期时间不能晚于 9999 年')
    expect(ttlDraftProblem({ ...base, amount: 101 }, now)).toBeNull()
    const far = { ...base, mode: 'absolute' as const, absolute: '2999-01-01T00:00' }
    expect(ttlDraftProblem(far, now, max)).not.toBeNull()
  })

  it('useTtlDraft：清空数值框时 invalid、没有结果时刻；填回去就恢复', () => {
    const scope = effectScope()
    const draft = ref<TtlDraft>({ ...base })
    const state = scope.run(() => useTtlDraft(draft))!
    expect(state.invalid.value).toBe(false)
    expect(state.resultAt.value).not.toBeNull()

    draft.value = { ...draft.value, amount: '' as unknown as number }
    expect(state.invalid.value).toBe(true)
    expect(state.problem.value).toBe('过期时间至少 1 秒')
    expect(state.resultAt.value).toBeNull()
    expect(state.problemNow()).toBe('过期时间至少 1 秒')

    draft.value = { ...draft.value, amount: 5 }
    expect(state.invalid.value).toBe(false)
    expect(state.value.value).toBe(5)
    scope.stop()
  })

  it('problemNow 拿提交那一刻的时间判：打开时还在未来的绝对时刻，停一会儿就过去了', () => {
    const scope = effectScope()
    const value = toDateTimeLocalValue(new Date(Date.now() + 10 * 60_000))
    const target = new Date(value).getTime()
    const draft = ref<TtlDraft>({ ...base, mode: 'absolute', absolute: value })
    const state = scope.run(() => useTtlDraft(draft))!
    expect(state.invalid.value).toBe(false)

    const spy = vi.spyOn(Date, 'now').mockReturnValue(target + 1)
    expect(state.problemNow()).toBe('绝对时刻必须晚于当前时间')
    spy.mockRestore()
    scope.stop()
  })
})

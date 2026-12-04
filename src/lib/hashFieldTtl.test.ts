import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'
import {
  MAX_FIELD_EXPIRY_UNIX,
  countdownDeadline,
  fieldTtlOutcomeNotice,
  fieldTtlRemaining,
  fieldTtlView,
  summarizeFieldTtlOutcomes,
  useCountdownClock,
} from './hashFieldTtl'

describe('fieldTtlRemaining', () => {
  it('没取到就是 null，-1 / -2 原样透传', () => {
    expect(fieldTtlRemaining(null, 0, 5000)).toBeNull()
    expect(fieldTtlRemaining(undefined, 0, 5000)).toBeNull()
    expect(fieldTtlRemaining(-1, 0, 5000)).toBe(-1)
    expect(fieldTtlRemaining(-2, 0, 5000)).toBe(-2)
  })

  it('按到达时刻本地递减，到 0 为止', () => {
    expect(fieldTtlRemaining(10, 1000, 1000)).toBe(10)
    expect(fieldTtlRemaining(10, 1000, 1999)).toBe(10)
    expect(fieldTtlRemaining(10, 1000, 4000)).toBe(7)
    expect(fieldTtlRemaining(10, 1000, 60_000)).toBe(0)
  })

  it('共享时钟还停在这一页到达之前：不能多出秒数', () => {
    expect(fieldTtlRemaining(10, 5000, 3000)).toBe(10)
  })
})

describe('countdownDeadline', () => {
  it('取最后一个归零的时刻，跳过没取到、不过期、已不存在、已为 0 的', () => {
    expect(
      countdownDeadline([
        { ttl: 5, at: 1000 },
        { ttl: 3, at: 4000 },
        { ttl: null, at: 0 },
        { ttl: undefined, at: 0 },
        { ttl: -1, at: 0 },
        { ttl: -2, at: 0 },
        { ttl: 0, at: 9000 },
      ]),
    ).toBe(7000)
  })

  it('没有在倒数的字段就是 null', () => {
    expect(countdownDeadline([])).toBeNull()
    expect(countdownDeadline([{ ttl: -1, at: 0 }, { ttl: null, at: 0 }])).toBeNull()
  })
})

describe('fieldTtlView', () => {
  it('沿用 key 级 chip 的状态与文案；-2 与归零都是「已过期」', () => {
    expect(fieldTtlView(null, 60)).toEqual({ state: 'unknown', text: '—' })
    expect(fieldTtlView(-1, 60)).toEqual({ state: 'persist', text: '不过期' })
    expect(fieldTtlView(3600, 60)).toEqual({ state: 'live', text: '01:00:00' })
    expect(fieldTtlView(30, 60)).toEqual({ state: 'soon', text: '00:00:30' })
    expect(fieldTtlView(0, 60)).toEqual({ state: 'gone', text: '已过期' })
    expect(fieldTtlView(-2, 60)).toEqual({ state: 'gone', text: '已过期' })
  })
})

describe('结局文案', () => {
  it('单字段：deleted / missing 明确说字段已不在', () => {
    expect(fieldTtlOutcomeNotice('applied', 'relative')).toMatchObject({ kind: 'ok', text: '过期时间已更新' })
    expect(fieldTtlOutcomeNotice('applied', 'persist')).toMatchObject({ kind: 'ok', text: '已移除过期时间' })
    expect(fieldTtlOutcomeNotice('noTtl', 'persist')).toMatchObject({ kind: 'info' })
    expect(fieldTtlOutcomeNotice('deleted', 'absolute')).toMatchObject({ kind: 'warn', text: '字段已被删除' })
    expect(fieldTtlOutcomeNotice('missing', 'relative')).toMatchObject({ kind: 'warn', text: '字段已不存在' })
    // 后端少给了一格也不能当成功
    expect(fieldTtlOutcomeNotice(undefined, 'relative')).toMatchObject({ kind: 'warn' })
  })

  it('批量汇总：已设置总是写出，其余零项省略', () => {
    const outcomes = [
      ...Array<'applied'>(12).fill('applied'),
      ...Array<'conditionNotMet'>(3).fill('conditionNotMet'),
      'missing' as const,
    ]
    const notice = summarizeFieldTtlOutcomes(outcomes, 'relative')
    expect(notice.text).toBe('已设置 12，条件不满足 3，已不存在 1')
    expect(notice.kind).toBe('warn')
    expect(notice.detail).not.toBeNull()

    expect(summarizeFieldTtlOutcomes(['applied', 'applied'], 'absolute')).toEqual({
      kind: 'ok',
      text: '已设置 2',
      detail: null,
    })
    expect(summarizeFieldTtlOutcomes(['conditionNotMet'], 'relative')).toMatchObject({
      kind: 'info',
      text: '已设置 0，条件不满足 1',
    })
    expect(summarizeFieldTtlOutcomes(['applied', 'noTtl', 'deleted'], 'persist').text).toBe(
      '已移除过期时间 1，本来就不过期 1，到期已删除 1',
    )
  })
})

/* node 环境没有 window；定时器转给（被假定时器接管的）全局，performance 一起假掉 */
describe('useCountdownClock', () => {
  vi.stubGlobal('window', globalThis)

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'performance'] })
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  function mount(initial: number | null) {
    const scope = effectScope()
    const deadline = ref<number | null>(initial)
    const now = scope.run(() => useCountdownClock(deadline))!
    return { scope, deadline, now }
  }

  it('没有在倒数的字段就不走', () => {
    const { now } = mount(null)
    const start = now.value
    vi.advanceTimersByTime(5000)
    expect(now.value).toBe(start)
    expect(vi.getTimerCount()).toBe(0)
  })

  it('每秒一跳，过了截止时刻自己停', () => {
    const start = performance.now()
    const { now } = mount(start + 2500)
    vi.advanceTimersByTime(1000)
    expect(now.value).toBe(start + 1000)
    vi.advanceTimersByTime(2000)
    expect(now.value).toBe(start + 3000)
    expect(vi.getTimerCount()).toBe(0)
  })

  it('截止时刻变了（加载了更多页）就按新的重起，只有一个定时器', async () => {
    const start = performance.now()
    const { deadline } = mount(start + 1500)
    deadline.value = start + 10_000
    await nextTick()
    expect(vi.getTimerCount()).toBe(1)
    vi.advanceTimersByTime(5000)
    expect(vi.getTimerCount()).toBe(1)
  })

  it('作用域销毁（组件卸载）后停', () => {
    const { scope } = mount(performance.now() + 60_000)
    expect(vi.getTimerCount()).toBe(1)
    scope.stop()
    expect(vi.getTimerCount()).toBe(0)
  })
})

describe('MAX_FIELD_EXPIRY_UNIX', () => {
  it('是 9999-12-31 23:59:59 UTC，与后端同值', () => {
    expect(MAX_FIELD_EXPIRY_UNIX).toBe(Date.UTC(9999, 11, 31, 23, 59, 59) / 1000)
    expect(MAX_FIELD_EXPIRY_UNIX).toBe(253_402_300_799)
  })
})

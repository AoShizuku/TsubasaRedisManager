import { describe, expect, it } from 'vitest'
import { formatDuration } from './format'
import { base64FromText } from './redisText'
import {
  formatInactive,
  isFatalDeliveries,
  parseIdleFilter,
  pendingTotal,
} from './streamGroups'
import type { StreamPendingSummary } from '@/types/ipc'

const name = (text: string) => ({ text, base64: null, totalBytes: null })

describe('formatDuration', () => {
  it('keeps two units and floors', () => {
    expect(formatDuration(0)).toBe('0 毫秒')
    expect(formatDuration(999)).toBe('999 毫秒')
    expect(formatDuration(1_999)).toBe('1 秒')
    expect(formatDuration(59_999)).toBe('59 秒')
    expect(formatDuration(60_000)).toBe('1 分 00 秒')
    expect(formatDuration(18 * 60_000 + 9_500)).toBe('18 分 09 秒')
    expect(formatDuration(3_600_000 + 5 * 60_000)).toBe('1 小时 05 分')
    expect(formatDuration(3 * 86_400_000 + 4 * 3_600_000 + 59 * 60_000)).toBe('3 天 04 小时')
  })

  it('clamps negatives and rejects non-finite', () => {
    expect(formatDuration(-5)).toBe('0 毫秒')
    expect(formatDuration(Number.NaN)).toBe('—')
    expect(formatDuration(Number.POSITIVE_INFINITY)).toBe('—')
  })
})

describe('isFatalDeliveries', () => {
  it('treats LLONG_MAX (already lossy in JS) as the XNACK FATAL marker', () => {
    // 9223372036854775807 到 JS 里变成 9223372036854775808
    expect(isFatalDeliveries(Number('9223372036854775807'))).toBe(true)
    expect(isFatalDeliveries(Number.MAX_SAFE_INTEGER)).toBe(true)
    expect(isFatalDeliveries(Number.MAX_SAFE_INTEGER - 1)).toBe(false)
    expect(isFatalDeliveries(3)).toBe(false)
  })
})

describe('formatInactive', () => {
  it('distinguishes absent, never and a duration', () => {
    expect(formatInactive(null)).toBe('—')
    expect(formatInactive(-1)).toBe('从未')
    expect(formatInactive(2_000)).toBe('2 秒')
  })
})

describe('pendingTotal', () => {
  const summary: StreamPendingSummary = {
    count: 7,
    minId: '1-0',
    maxId: '9-0',
    consumers: [
      { name: name('worker-1'), count: 5 },
      { name: name('worker-2'), count: 2 },
    ],
  }

  it('uses the summary count when unfiltered', () => {
    expect(pendingTotal(summary, null, null)).toBe(7)
  })

  it('uses the per-consumer count for a holder filter, 0 for a holder without pending', () => {
    expect(pendingTotal(summary, base64FromText('worker-2'), null)).toBe(2)
    expect(pendingTotal(summary, base64FromText('worker-9'), null)).toBe(0)
  })

  it('is unknown with an idle filter or before the summary arrives', () => {
    expect(pendingTotal(summary, null, 1_000)).toBeNull()
    expect(pendingTotal(null, null, null)).toBeNull()
  })
})

describe('parseIdleFilter', () => {
  it('treats empty and zero as no filter', () => {
    expect(parseIdleFilter('', 1_000)).toEqual({ ok: true, ms: null })
    expect(parseIdleFilter('  ', 1_000)).toEqual({ ok: true, ms: null })
    expect(parseIdleFilter('0', 60_000)).toEqual({ ok: true, ms: null })
  })

  it('multiplies by the unit', () => {
    expect(parseIdleFilter('5', 60_000)).toEqual({ ok: true, ms: 300_000 })
    expect(parseIdleFilter(' 2 ', 1_000)).toEqual({ ok: true, ms: 2_000 })
  })

  it('rejects anything but a non-negative integer', () => {
    for (const text of ['-1', '1.5', '1e3', 'abc']) {
      expect(parseIdleFilter(text, 1_000).ok).toBe(false)
    }
    expect(parseIdleFilter('9'.repeat(20), 3_600_000).ok).toBe(false)
  })
})

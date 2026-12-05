import { describe, expect, it } from 'vitest'
import { formatDuration } from './format'
import { base64FromText } from './redisText'
import {
  ackDeleteNote,
  ackRefPolicies,
  ackShortfallNote,
  claimShortfallNote,
  formatInactive,
  groupNamed,
  isFatalDeliveries,
  isReleasedEntry,
  markupParts,
  MAX_AUTOCLAIM_LIMIT,
  minIdleOf,
  NACK_MODES,
  nackShortfallNote,
  parseAutoclaimLimit,
  parseClaimIdle,
  parseIdleFilter,
  parseMinIdle,
  pendingTotal,
  positionArg,
  readPositionEffect,
  RELEASED_CLAIM_IDLE_MS,
} from './streamGroups'
import type { StreamPendingEntry, StreamPendingSummary } from '@/types/ipc'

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

describe('minIdleOf', () => {
  const entry = (idleMs: number): StreamPendingEntry => ({ id: '1-0', consumer: name('c'), idleMs, deliveries: 1 })

  it('takes the smallest idle seen among the checked rows', () => {
    expect(minIdleOf([entry(5_000), entry(1_200), entry(9_000)])).toBe(1_200)
  })

  it('is 0 for nothing checked', () => {
    expect(minIdleOf([])).toBe(0)
  })

  it('ignores released rows (idle -1) instead of dropping the default to 0', () => {
    expect(minIdleOf([entry(-1), entry(4_000), entry(-1), entry(2_500)])).toBe(2_500)
  })

  it('falls back to one day when every checked row is released', () => {
    expect(minIdleOf([entry(-1), entry(-1)])).toBe(RELEASED_CLAIM_IDLE_MS)
    expect(RELEASED_CLAIM_IDLE_MS).toBe(86_400_000)
  })
})

describe('parseClaimIdle', () => {
  it('accepts non-negative integer milliseconds, including 0', () => {
    expect(parseClaimIdle('0')).toEqual({ ok: true, ms: 0 })
    expect(parseClaimIdle(' 1500 ')).toEqual({ ok: true, ms: 1_500 })
  })

  it('rejects empty, fractions, negatives and unsafe integers', () => {
    for (const text of ['', ' ', '-1', '1.5', '1e3', 'abc', '9'.repeat(20)]) {
      expect(parseClaimIdle(text).ok).toBe(false)
    }
  })
})

describe('shortfall notes', () => {
  it('say nothing when everything went through', () => {
    expect(ackShortfallNote(0)).toBeNull()
    expect(claimShortfallNote(0)).toBeNull()
  })

  it('name the count and the likely causes', () => {
    expect(ackShortfallNote(3)).toContain('另外 3 条')
    expect(ackShortfallNote(3)).toContain('被别处确认')
    const claim = claimShortfallNote(1_200)
    expect(claim).toContain('另外 1,200 条')
    for (const cause of ['已被确认', '被别人认领', '条目已被删除']) expect(claim).toContain(cause)
  })
})

describe('isReleasedEntry', () => {
  it('reads the -1 idle that XPENDING reports after XNACK', () => {
    expect(isReleasedEntry({ idleMs: -1 })).toBe(true)
    expect(isReleasedEntry({ idleMs: 0 })).toBe(false)
    expect(isReleasedEntry({ idleMs: 12_000 })).toBe(false)
  })
})

describe('parseMinIdle', () => {
  it('requires a value: 0 claims everything and has to be written out', () => {
    expect(parseMinIdle('', 60_000)).toEqual({ ok: false, reason: '要填最小闲置时间' })
    expect(parseMinIdle('0', 60_000)).toEqual({ ok: true, ms: 0 })
    expect(parseMinIdle(' 5 ', 60_000)).toEqual({ ok: true, ms: 300_000 })
  })

  it('rejects fractions, negatives and unsafe products', () => {
    for (const text of ['-1', '1.5', '1e3', 'abc', '9'.repeat(16)]) {
      expect(parseMinIdle(text, 3_600_000).ok).toBe(false)
    }
  })
})

describe('parseAutoclaimLimit', () => {
  it('accepts 1 … the backend limit', () => {
    expect(parseAutoclaimLimit('1')).toEqual({ ok: true, value: 1 })
    expect(parseAutoclaimLimit(String(MAX_AUTOCLAIM_LIMIT))).toEqual({ ok: true, value: MAX_AUTOCLAIM_LIMIT })
  })

  it('rejects 0, over the limit and non-integers', () => {
    for (const text of ['', '0', String(MAX_AUTOCLAIM_LIMIT + 1), '1.5', '-3', 'x']) {
      expect(parseAutoclaimLimit(text).ok).toBe(false)
    }
  })
})

describe('NACK_MODES', () => {
  it('lists the three modes in the order of the dialog, each saying what happens to the delivery count', () => {
    expect(NACK_MODES.map((mode) => mode.value)).toEqual(['silent', 'fail', 'fatal'])
    for (const mode of NACK_MODES) expect(mode.effect()).toContain('投递次数')
  })

  it('reports a shortfall only when something was not in the PEL', () => {
    expect(nackShortfallNote(0)).toBeNull()
    expect(nackShortfallNote(2)).toContain('另外 2 条')
  })
})

describe('group positions', () => {
  it('map to the arguments the backend takes', () => {
    expect(positionArg({ kind: 'tail' })).toBe('$')
    expect(positionArg({ kind: 'head' })).toBe('0')
    expect(positionArg({ kind: 'id', id: '5-1' })).toBe('5-1')
  })

  it('compare a new read position with the current one', () => {
    expect(readPositionEffect('5-1', { kind: 'id', id: '3-1' })).toBe('back')
    expect(readPositionEffect('5-1', { kind: 'id', id: '5-2' })).toBe('forward')
    expect(readPositionEffect('5-1', { kind: 'id', id: '5-1' })).toBe('same')
    expect(readPositionEffect('5-1', { kind: 'head' })).toBe('back')
    expect(readPositionEffect('0-0', { kind: 'head' })).toBe('same')
    // `$` 的落点前端不知道
    expect(readPositionEffect('5-1', { kind: 'tail' })).toBe('tail')
    expect(readPositionEffect('garbage', { kind: 'id', id: '1-1' })).toBe('unknown')
  })
})

describe('groupNamed', () => {
  it('matches by bytes, not by the displayed text', () => {
    const groups = [
      { name: name('g'), consumers: 0, pending: 0, lastDeliveredId: '0-0', entriesRead: null, lag: null },
      { name: { text: null, base64: '/w==', totalBytes: null }, consumers: 0, pending: 0, lastDeliveredId: '0-0', entriesRead: null, lag: null },
    ]
    expect(groupNamed(groups, base64FromText('g'))?.lastDeliveredId).toBe('0-0')
    expect(groupNamed(groups, '/w==')).toBe(groups[1])
    expect(groupNamed(groups, base64FromText('ff'))).toBeNull()
  })
})

describe('ack and delete (XACKDEL)', () => {
  it('defaults to acked, the only policy that leaves other groups alone', () => {
    expect(ackRefPolicies()[0]?.value).toBe('acked')
    expect(ackRefPolicies().map((option) => option.value).sort()).toEqual(['acked', 'delRef', 'keepRef'])
  })
  it('counts referenced ones as acknowledged but kept', () => {
    expect(ackDeleteNote({ deleted: 3, referenced: 0, missing: 0 })).toEqual({
      level: 'ok',
      title: '已确认并删除 3 条消息',
      detail: undefined,
    })
    const kept = ackDeleteNote({ deleted: 1, referenced: 2, missing: 0 })
    expect(kept.title).toBe('已确认 3 条消息，删除其中 1 条')
    expect(kept.detail).toContain('2 条已确认，但还有其他消费组没读到或没确认')
    const missing = ackDeleteNote({ deleted: 1, referenced: 0, missing: 1 })
    expect(missing.level).toBe('warn')
    expect(missing.detail).toContain('没有确认也没有删除')
  })
})

describe('markupParts', () => {
  it('splits bold, code and input markers, keeping the text around them', () => {
    expect(markupParts('ID 大于 {code}1-0{/code}、不大于 {code}5-0{/code} 的消息')).toEqual([
      { kind: 'text', text: 'ID 大于 ' },
      { kind: 'code', text: '1-0' },
      { kind: 'text', text: '、不大于 ' },
      { kind: 'code', text: '5-0' },
      { kind: 'text', text: ' 的消息' },
    ])
    expect(markupParts('{b}3{/b} selected')).toEqual([
      { kind: 'b', text: '3' },
      { kind: 'text', text: ' selected' },
    ])
    expect(markupParts('只认领闲置至少 {input} 毫秒的')).toEqual([
      { kind: 'text', text: '只认领闲置至少 ' },
      { kind: 'input', text: '' },
      { kind: 'text', text: ' 毫秒的' },
    ])
  })

  it('leaves unpaired or unknown braces as text', () => {
    expect(markupParts('a {b}b{/code} {x} c')).toEqual([{ kind: 'text', text: 'a {b}b{/code} {x} c' }])
    expect(markupParts('')).toEqual([])
  })
})

import { describe, expect, it } from 'vitest'
import {
  compareStreamIds,
  countOutcomes,
  ENTRY_REF_POLICIES,
  entryDeleteNote,
  estimateMaxLenTrim,
  idsWithOutcome,
  insertStreamEntry,
  parseMaxLen,
  parseMinId,
  parseStreamId,
  parseXaddId,
  streamFieldInputs,
  streamInsertPosition,
} from './streamWrite'
import { MAX_INITIAL_ROWS, newInitialRow } from './keyCreation'

const U64_MAX = '18446744073709551615'
const U64_OVER = '18446744073709551616'

describe('XADD ID', () => {
  it('accepts * and full <ms>-<seq> ids', () => {
    expect(parseXaddId('*')).toEqual({ ok: true, value: '*' })
    expect(parseXaddId('1526919030474-55')).toEqual({ ok: true, value: '1526919030474-55' })
    expect(parseXaddId('0-1')).toEqual({ ok: true, value: '0-1' })
    expect(parseXaddId('1-0')).toEqual({ ok: true, value: '1-0' })
  })
  it('accepts both parts at the u64 maximum beyond the JS safe integer range', () => {
    expect(parseXaddId(`${U64_MAX}-${U64_MAX}`)).toEqual({ ok: true, value: `${U64_MAX}-${U64_MAX}` })
    expect(parseXaddId('9007199254740993-0')).toEqual({ ok: true, value: '9007199254740993-0' })
  })
  it('rejects overflow in either part', () => {
    for (const id of [`${U64_OVER}-0`, `1-${U64_OVER}`]) {
      const result = parseXaddId(id)
      expect(result.ok).toBe(false)
      if (!result.ok) expect(result.reason).toContain(U64_MAX)
    }
  })
  it('rejects 0-0 with an explanation', () => {
    expect(parseXaddId('0-0')).toEqual({ ok: false, reason: 'ID 必须大于 0-0' })
    expect(parseXaddId('000-00')).toEqual({ ok: false, reason: 'ID 必须大于 0-0' })
  })
  it('normalizes leading zeros the way the server reads them', () => {
    expect(parseXaddId('007-01')).toEqual({ ok: true, value: '7-1' })
  })
  it('rejects empty input, bare ms, signs, inner spaces and other shapes', () => {
    for (const id of ['', '   ', '5', '-1-0', '1--1', '+1-0', '1-+1', '1 -0', '1- 0', '1-0-0', '1.5-0', '1e3-0', '1-*', '**', '-', '1-', '-1', 'abc']) {
      expect(parseXaddId(id).ok, id).toBe(false)
    }
    const empty = parseXaddId('')
    if (!empty.ok) expect(empty.reason).toContain('*')
  })
  it('ignores surrounding whitespace', () => {
    expect(parseXaddId('  1-2\n')).toEqual({ ok: true, value: '1-2' })
    expect(parseXaddId(' * ')).toEqual({ ok: true, value: '*' })
  })
})

describe('MINID threshold', () => {
  it('accepts bare ms and full ids including 0 and 0-0', () => {
    expect(parseMinId('1526919030474')).toEqual({ ok: true, value: '1526919030474' })
    expect(parseMinId('5-3')).toEqual({ ok: true, value: '5-3' })
    expect(parseMinId('0')).toEqual({ ok: true, value: '0' })
    expect(parseMinId('0-0')).toEqual({ ok: true, value: '0-0' })
    expect(parseMinId('0010')).toEqual({ ok: true, value: '10' })
    expect(parseMinId(U64_MAX)).toEqual({ ok: true, value: U64_MAX })
  })
  it('rejects empty, *, signs, spaces inside and overflow', () => {
    for (const id of ['', '  ', '*', '-1', '1-', '-', '1 2', '1-2-3', U64_OVER, `1-${U64_OVER}`, '1-*']) {
      expect(parseMinId(id).ok, id).toBe(false)
    }
  })
})

describe('MAXLEN', () => {
  it('parses non-negative integers up to the server long long', () => {
    expect(parseMaxLen('0')).toEqual({ ok: true, value: 0n })
    expect(parseMaxLen(' 0100 ')).toEqual({ ok: true, value: 100n })
    expect(parseMaxLen('9223372036854775807')).toEqual({ ok: true, value: 9223372036854775807n })
    for (const text of ['', '-1', '+1', '1.5', '1e3', '1 0', '9223372036854775808', U64_MAX]) {
      expect(parseMaxLen(text).ok, text).toBe(false)
    }
  })
  it('estimates exact deletions as max(0, length - n)', () => {
    expect(estimateMaxLenTrim(100, 30n, false)).toEqual({ count: 70, upperBound: false })
    expect(estimateMaxLenTrim(100, 0n, false)).toEqual({ count: 100, upperBound: false })
    expect(estimateMaxLenTrim(100, 100n, false)).toEqual({ count: 0, upperBound: false })
    expect(estimateMaxLenTrim(100, 500n, false)).toEqual({ count: 0, upperBound: false })
    expect(estimateMaxLenTrim(0, 0n, false)).toEqual({ count: 0, upperBound: false })
    expect(estimateMaxLenTrim(5, 9223372036854775807n, false)).toEqual({ count: 0, upperBound: false })
  })
  it('turns the estimate into an upper bound when approximate, except when nothing is due', () => {
    expect(estimateMaxLenTrim(100, 30n, true)).toEqual({ count: 70, upperBound: true })
    expect(estimateMaxLenTrim(100, 0n, true)).toEqual({ count: 100, upperBound: true })
    expect(estimateMaxLenTrim(10, 20n, true)).toEqual({ count: 0, upperBound: false })
  })
})

describe('insert position after XADD', () => {
  it('goes to the head when newest first, regardless of completeness', () => {
    expect(streamInsertPosition(true, true)).toBe('head')
    expect(streamInsertPosition(true, false)).toBe('head')
  })
  it('appends only when oldest first and fully loaded', () => {
    expect(streamInsertPosition(false, true)).toBe('tail')
    expect(streamInsertPosition(false, false)).toBe('none')
  })
})

describe('XADD insertion', () => {
  const rows = [{ id: '3-0' }, { id: '2-0' }]
  it('puts the new entry at the head or the tail', () => {
    expect(insertStreamEntry(rows, { id: '4-0' }, 'head')?.map(row => row.id)).toEqual(['4-0', '3-0', '2-0'])
    expect(insertStreamEntry(rows, { id: '4-0' }, 'tail')?.map(row => row.id)).toEqual(['3-0', '2-0', '4-0'])
  })
  it('does not mutate the loaded rows', () => {
    insertStreamEntry(rows, { id: '4-0' }, 'head')
    expect(rows.map(row => row.id)).toEqual(['3-0', '2-0'])
  })
  it('leaves the table alone when the entry falls outside the loaded range', () => {
    expect(insertStreamEntry(rows, { id: '4-0' }, 'none')).toBeNull()
  })
  it('never inserts an id that is already loaded', () => {
    expect(insertStreamEntry(rows, { id: '3-0' }, 'head')).toBeNull()
    expect(insertStreamEntry(rows, { id: '2-0' }, 'tail')).toBeNull()
  })
  it('inserts into an empty table', () => {
    expect(insertStreamEntry([], { id: '1-1' }, 'tail')).toEqual([{ id: '1-1' }])
  })
})

describe('XADD fields', () => {
  it('keeps duplicate field names and encodes bytes', () => {
    const a = { ...newInitialRow(), field: { text: 'a', encoding: 'text' as const }, value: { text: '1', encoding: 'text' as const } }
    const b = { ...newInitialRow(), field: { text: 'YQ==', encoding: 'base64' as const }, value: { text: '', encoding: 'text' as const } }
    expect(streamFieldInputs([a, b])).toEqual([
      { fieldBase64: 'YQ==', valueBase64: 'MQ==' },
      { fieldBase64: 'YQ==', valueBase64: '' },
    ])
  })
  it('needs between one and the row limit', () => {
    expect(() => streamFieldInputs([])).toThrow()
    expect(() => streamFieldInputs(Array.from({ length: MAX_INITIAL_ROWS + 1 }, newInitialRow))).toThrow()
    expect(streamFieldInputs(Array.from({ length: MAX_INITIAL_ROWS }, newInitialRow))).toHaveLength(MAX_INITIAL_ROWS)
  })
})

describe('parseStreamId', () => {
  it('takes a full id, including 0-0, and normalizes leading zeros', () => {
    expect(parseStreamId(' 0-0 ')).toEqual({ ok: true, value: '0-0' })
    expect(parseStreamId('0017-01')).toEqual({ ok: true, value: '17-1' })
  })

  it('refuses bare milliseconds, specials and junk', () => {
    for (const bad of ['', '5', '$', '*', '-', '+', '1-', '1-2-3', '-1-0', '1.5-0']) {
      expect(parseStreamId(bad).ok, bad).toBe(false)
    }
    expect(parseStreamId('18446744073709551616-0').ok).toBe(false)
  })
})

describe('compareStreamIds', () => {
  it('orders by milliseconds, then sequence, beyond safe integers', () => {
    expect(compareStreamIds('1-9', '2-0')).toBe(-1)
    expect(compareStreamIds('2-1', '2-0')).toBe(1)
    expect(compareStreamIds('5-5', '5-5')).toBe(0)
    expect(compareStreamIds('9007199254740993-0', '9007199254740992-0')).toBe(1)
    expect(compareStreamIds('1-18446744073709551615', '1-18446744073709551614')).toBe(1)
  })
})

describe('ref-policy deletes', () => {
  it('defaults to keepRef, the same thing XDEL does', () => {
    expect(ENTRY_REF_POLICIES.map((option) => option.value)).toEqual(['keepRef', 'delRef', 'acked'])
  })
  it('counts outcomes and picks ids by outcome in request order', () => {
    const ids = ['1-1', '2-1', '3-1', '4-1']
    const outcomes = ['deleted', 'referenced', 'missing', 'deleted'] as const
    expect(countOutcomes(outcomes)).toEqual({ deleted: 2, referenced: 1, missing: 1 })
    expect(idsWithOutcome(ids, outcomes, ['deleted', 'missing'])).toEqual(['1-1', '3-1', '4-1'])
    expect(idsWithOutcome(ids, outcomes, ['deleted'])).toEqual(['1-1', '4-1'])
  })
  it('never removes a row whose outcome is unknown', () => {
    expect(idsWithOutcome(['1-1', '2-1'], ['deleted'], ['deleted', 'missing'])).toEqual(['1-1'])
  })
  it('writes what was deleted, what was kept for references and what was already gone', () => {
    expect(entryDeleteNote({ deleted: 3, referenced: 0, missing: 0 })).toEqual({
      level: 'ok',
      title: '已删除 3 条消息',
      detail: undefined,
    })
    const kept = entryDeleteNote({ deleted: 2, referenced: 1, missing: 0 })
    // 按 acked 留下的是用户选的结果，不是警告
    expect(kept.level).toBe('ok')
    expect(kept.detail).toContain('1 条还有消费组没读到或没确认')
    const gone = entryDeleteNote({ deleted: 1, referenced: 0, missing: 2 })
    expect(gone.level).toBe('warn')
    expect(gone.detail).toContain('2 条已经不存在')
    expect(entryDeleteNote({ deleted: 0, referenced: 3, missing: 0 }).level).toBe('warn')
  })
})

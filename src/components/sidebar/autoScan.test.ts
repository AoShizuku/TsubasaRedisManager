import { describe, expect, it } from 'vitest'
import { autoScanTargets, moreRowsInView, type MoreRow } from './autoScan'
import type { SidebarRow } from './sidebarRows'

function more(sessionId: string, patch: Partial<MoreRow> = {}): MoreRow {
  return {
    kind: 'more',
    id: `more:${sessionId}`,
    depth: 2,
    sessionId,
    loading: false,
    loaded: 500,
    truncated: false,
    total: 2_000_000,
    ...patch,
  }
}

function hint(id: string): SidebarRow {
  return { kind: 'hint', id, depth: 2, text: '' }
}

const never = () => false

describe('moreRowsInView', () => {
  const rows: SidebarRow[] = [hint('a'), more('s1'), hint('b'), hint('c'), more('s2')]
  const indices = [1, 4]

  it('只取视口上下沿之间的行，边界含在内', () => {
    expect(moreRowsInView(rows, indices, 0, 3).map((row) => row.id)).toEqual(['more:s1'])
    expect(moreRowsInView(rows, indices, 1, 4).map((row) => row.id)).toEqual([
      'more:s1',
      'more:s2',
    ])
    expect(moreRowsInView(rows, indices, 2, 3)).toEqual([])
  })

  it('下标指向的已不是「加载更多」行时跳过', () => {
    expect(moreRowsInView([hint('a'), hint('b')], [1], 0, 1)).toEqual([])
  })
})

describe('autoScanTargets', () => {
  it('新进入视口的行触发对应会话', () => {
    expect(autoScanTargets(new Set(), [more('s1')], never)).toEqual(['s1'])
  })

  it('一直待在视口里的行不再触发 —— 否则一批接一批扫到上限', () => {
    expect(autoScanTargets(new Set(['more:s1']), [more('s1')], never)).toEqual([])
  })

  it('只触发新进入的那一个', () => {
    const inView = [more('s1'), more('s2')]
    expect(autoScanTargets(new Set(['more:s1']), inView, never)).toEqual(['s2'])
  })

  it('触到树节点上限后要用户显式继续', () => {
    expect(autoScanTargets(new Set(), [more('s1', { truncated: true })], never)).toEqual([])
  })

  it('扫描在途不重复触发', () => {
    expect(autoScanTargets(new Set(), [more('s1', { loading: true })], never)).toEqual([])
  })

  it('上次扫描失败不自动重试', () => {
    expect(autoScanTargets(new Set(), [more('s1')], (id) => id === 's1')).toEqual([])
  })
})

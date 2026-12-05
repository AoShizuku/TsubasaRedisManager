import { describe, expect, it } from 'vitest'
import { t } from '@/i18n'
import {
  exportFileName,
  fileTimestamp,
  skippedOf,
  transferToast,
  type TransferOutcome,
} from './transfer'

const AT = new Date(2026, 0, 5, 9, 7, 3)

function outcome(partial: Partial<TransferOutcome>): TransferOutcome {
  return { status: 'completed', processed: 0, succeeded: 0, failed: 0, message: null, ...partial }
}

describe('exportFileName', () => {
  it('单机带 db，时间戳是本地时间 yyyyMMdd-HHmmss', () => {
    expect(fileTimestamp(AT)).toBe('20260105-090703')
    expect(exportFileName('local', 3, AT)).toBe('local-db3-20260105-090703.csv')
  })

  it('集群没有 db，不带这一段', () => {
    expect(exportFileName('prod-cluster', null, AT)).toBe('prod-cluster-20260105-090703.csv')
  })

  it('Windows 非法字符换成 _', () => {
    expect(exportFileName('127.0.0.1:6379 <a|b>/c\\d?*"', 0, AT)).toBe(
      '127.0.0.1_6379 _a_b__c_d___-db0-20260105-090703.csv',
    )
  })

  it('首尾的点与空格去掉，剩下空串用 redis', () => {
    expect(exportFileName('  .cache. ', 0, AT)).toBe('cache-db0-20260105-090703.csv')
    expect(exportFileName(' .. ', 0, AT)).toBe('redis-db0-20260105-090703.csv')
  })
})

describe('skippedOf', () => {
  it('是 processed - succeeded - failed，不为负', () => {
    expect(skippedOf(outcome({ processed: 100, succeeded: 87, failed: 3 }))).toBe(10)
    expect(skippedOf(outcome({ processed: 1, succeeded: 1, failed: 1 }))).toBe(0)
  })
})

describe('transferToast', () => {
  it('导出：已跳过要说出来，零项省略', () => {
    expect(transferToast('export', outcome({ processed: 100, succeeded: 87 }))).toEqual({
      kind: 'ok',
      text: '已导出 87 个 Key · 已跳过 13 个（已不存在）',
      detail: null,
    })
    expect(transferToast('export', outcome({ processed: 5, succeeded: 5 })).text).toBe(
      '已导出 5 个 Key',
    )
  })

  it('导入 Key：已存在未覆盖算跳过，有失败用 danger 并带摘要', () => {
    const toast = transferToast(
      'importKeys',
      outcome({ processed: 10, succeeded: 6, failed: 1, message: 'line 3: ERR …' }),
    )
    expect(toast).toEqual({
      kind: 'danger',
      text: '已导入 6 个 Key · 已跳过 3 个（已存在，未覆盖） · 失败 1 个',
      detail: 'line 3: ERR …',
    })
  })

  it('导入成功时提醒树要重新扫描，什么都没导进去就不提', () => {
    expect(transferToast('importKeys', outcome({ processed: 3, succeeded: 3 }))).toEqual({
      kind: 'ok',
      text: '已导入 3 个 Key',
      detail: t.transfer.toast.treeHint,
    })
    expect(transferToast('importKeys', outcome({ processed: 3 })).detail).toBeNull()
    expect(transferToast('importCommands', outcome({ processed: 2, succeeded: 2 })).detail).toBe(
      t.transfer.toast.treeHint,
    )
  })

  it('命令文件没有第三态', () => {
    expect(
      transferToast('importCommands', outcome({ processed: 4, succeeded: 3, failed: 1, message: 'm' })),
    ).toEqual({ kind: 'danger', text: '已执行 3 条命令 · 失败 1 条', detail: 'm' })
  })

  it('停止：导出不留文件，导入说出已经落进库里的', () => {
    expect(transferToast('export', outcome({ status: 'cancelled', succeeded: 40 })).text).toBe(
      '已停止导出，没有生成文件',
    )
    expect(transferToast('importKeys', outcome({ status: 'cancelled', succeeded: 40 })).text).toBe(
      '已停止，已导入 40 个 Key',
    )
    expect(transferToast('importKeys', outcome({ status: 'cancelled' })).kind).toBe('warn')
  })

  it('失败带后端信息', () => {
    expect(transferToast('importCommands', outcome({ status: 'failed', message: 'boom' }))).toEqual({
      kind: 'danger',
      text: '导入命令失败',
      detail: 'boom',
    })
  })
})

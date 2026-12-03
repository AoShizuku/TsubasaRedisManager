import { formatCount } from './format'

/**
 * 导入 / 导出的纯逻辑：默认文件名、结果 toast。界面在 `ExportDialog.vue` / `ImportDialog.vue`，
 * 规则见 doc/frontend/import-export.md。
 */

/** 导入的两种文件格式。 */
export type ImportFormat = 'keys' | 'commands'

/** Windows 文件名里不能出现的字符（含控制字符）。其他平台的非法字符是它的子集。 */
const ILLEGAL_FILE_CHARS = /[<>:"/\\|?*\u0000-\u001f]/g

function pad(value: number, width = 2): string {
  return String(value).padStart(width, '0')
}

/** `yyyyMMdd-HHmmss`，本地时间。 */
export function fileTimestamp(at: Date): string {
  return (
    `${at.getFullYear()}${pad(at.getMonth() + 1)}${pad(at.getDate())}` +
    `-${pad(at.getHours())}${pad(at.getMinutes())}${pad(at.getSeconds())}`
  )
}

/**
 * 导出的默认文件名：`<连接名>-db<N>-<yyyyMMdd-HHmmss>.csv`，集群没有 db，不带这一段。
 *
 * 连接名是用户起的标签，什么字符都可能有（`prod/cache`、`127.0.0.1:6379`）：Windows 的非法字符
 * 换成 `_`，首尾的点与空格去掉（Windows 会静默吞掉结尾的点和空格），剩下空串就用 `redis`。
 */
export function exportFileName(connectionName: string, db: number | null, at: Date): string {
  const name = connectionName.replace(ILLEGAL_FILE_CHARS, '_').replace(/^[\s.]+|[\s.]+$/g, '')
  const parts = [name || 'redis']
  if (db !== null) parts.push(`db${db}`)
  parts.push(fileTimestamp(at))
  return `${parts.join('-')}.csv`
}

/** 任务结局里与 toast 相关的那几项，`TaskSummary` 的子集。 */
export interface TransferOutcome {
  status: 'started' | 'progress' | 'completed' | 'cancelled' | 'failed'
  processed: number
  succeeded: number
  failed: number
  message: string | null
}

export type TransferKind = 'export' | 'importKeys' | 'importCommands'

export interface TransferToast {
  kind: 'ok' | 'warn' | 'danger'
  text: string
  detail: string | null
}

/**
 * 「已跳过」是第三态：`processed - succeeded - failed`，后端不单独给字段
 * （doc/backend/tasks.md「导出与导入：已跳过是第三态」）。导出时是 key 已经不在了，
 * 导入 Key 时是不覆盖、目标已存在。命令文件没有第三态。
 */
export function skippedOf(outcome: TransferOutcome): number {
  return Math.max(0, outcome.processed - outcome.succeeded - outcome.failed)
}

export const TREE_HINT = 'Key 树是已加载的快照，重新扫描后显示新导入的 Key'

const VERB: Record<TransferKind, string> = {
  export: '导出',
  importKeys: '导入',
  importCommands: '导入命令',
}

/**
 * 任务结束后的 toast。**已跳过必须说出来**：导出 100 个只写了 87 行，不说就是「漏了 13 个」；
 * 导入时已存在的 key 没动，正是用户选的「不覆盖」，但也得让他知道有这么多。
 * 零项省略；有失败用 danger，detail 带后端摘要（含第一条失败的行号与原因）。
 */
export function transferToast(kind: TransferKind, outcome: TransferOutcome): TransferToast {
  const verb = VERB[kind]
  const unit = kind === 'importCommands' ? '条' : '个'
  if (outcome.status === 'failed') {
    return { kind: 'danger', text: `${verb}失败`, detail: outcome.message }
  }
  const done =
    kind === 'importCommands'
      ? `已执行 ${formatCount(outcome.succeeded)} 条命令`
      : `已${verb} ${formatCount(outcome.succeeded)} 个 Key`
  if (outcome.status === 'cancelled') {
    // 导出取消不留文件（doc/backend/tasks.md「边扫边写，完成才落地」），停下之前读出的 key 一并作废；
    // 导入停下之前恢复 / 执行的已经落进库里了，要说出来
    const text = kind === 'export' ? '已停止导出，没有生成文件' : `已停止，${done}`
    return { kind: 'warn', text, detail: null }
  }

  const parts = [done]
  const skipped = kind === 'importCommands' ? 0 : skippedOf(outcome)
  if (skipped > 0) {
    const why = kind === 'export' ? '已不存在' : '已存在，未覆盖'
    parts.push(`已跳过 ${formatCount(skipped)} 个（${why}）`)
  }
  if (outcome.failed > 0) {
    parts.push(`失败 ${formatCount(outcome.failed)} ${unit}`)
    return { kind: 'danger', text: parts.join(' · '), detail: outcome.message }
  }
  // 树是显式加载的快照，不跟着 keyspace 版本号刷新（doc/frontend/batch.md「结果反馈」）：
  // 新导入的 key 不会自己出现在树上，说一句，免得用户以为没导进去
  const detail = kind !== 'export' && outcome.succeeded > 0 ? TREE_HINT : null
  return { kind: 'ok', text: parts.join(' · '), detail }
}

import type { SidebarRow } from './sidebarRows'

export type MoreRow = Extract<SidebarRow, { kind: 'more' }>

/**
 * 真实视口里的「加载更多」行。
 *
 * 判的是视口，不是虚拟列表渲染了哪些行 —— 渲染范围带 overscan，
 * 按它判会在用户看见之前就触发。`first` / `last` 是视口上下沿所在行的下标。
 */
export function moreRowsInView(
  rows: readonly SidebarRow[],
  moreIndices: readonly number[],
  first: number,
  last: number,
): MoreRow[] {
  const found: MoreRow[] = []
  for (const index of moreIndices) {
    if (index < first || index > last) continue
    const row = rows[index]
    if (row?.kind === 'more') found.push(row)
  }
  return found
}

/**
 * 这次滚动该自动续扫哪些会话（doc/frontend/key-tree.md「浏览续扫：进入视口才触发」）。
 *
 * 只认**新进入**视口的行：一直待在视口里的不算。新 key 大多落进折叠着的文件夹，
 * 一批扫完「加载更多」常常原地不动 —— 按「在视口里」触发会一批接一批扫到上限，
 * 等于「打开 DB 就自动扫到 treeNodeLimit」。触到上限要用户显式继续；扫描在途不重复发；
 * 上次失败不自动重试，免得连接断了一滚就是一串失败请求。
 */
export function autoScanTargets(
  previouslyInView: ReadonlySet<string>,
  inView: readonly MoreRow[],
  failed: (sessionId: string) => boolean,
): string[] {
  return inView
    .filter(
      (row) =>
        !previouslyInView.has(row.id) && !row.loading && !row.truncated && !failed(row.sessionId),
    )
    .map((row) => row.sessionId)
}

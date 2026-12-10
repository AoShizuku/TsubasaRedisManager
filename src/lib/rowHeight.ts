/**
 * 虚拟化列表的行高（px），按密度（设置 → 外观 → 行高密度）。
 *
 * 行高在 `tokens.css`（`--h-tree`、`--h-row`）和这里各有一份：CSS 按变量画行，虚拟化要在 JS 里
 * 知道行高才能算位置。**改一处要改两处**，见 doc/architecture.md「行高有两份」。
 * JS 这一份只在这里：Key 树与 JSON 树共用 `TREE_ROW_HEIGHT`，数据表用 `TABLE_ROW_HEIGHT`。
 */

/** 对 `--h-tree`：紧凑 / 标准 / 宽松。 */
export const TREE_ROW_HEIGHT: Readonly<Record<string, number>> = { compact: 26, standard: 30, cozy: 34 }

/** 对 `--h-row`。 */
export const TABLE_ROW_HEIGHT: Readonly<Record<string, number>> = { compact: 30, standard: 34, cozy: 40 }

/** 存坏了的密度按标准处理，与 `tokens.css` 的 `:root` 默认值一致。 */
export function treeRowHeight(density: string): number {
  return TREE_ROW_HEIGHT[density] ?? TREE_ROW_HEIGHT.standard
}

export function tableRowHeight(density: string): number {
  return TABLE_ROW_HEIGHT[density] ?? TABLE_ROW_HEIGHT.standard
}

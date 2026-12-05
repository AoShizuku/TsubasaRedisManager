import { count } from '../helpers'

/** 位图模式。 */
export default {
  /* ── 工具条 ── */
  jumpPlaceholder: '跳到 bit offset，回车',
  findAfter: '从选中位之后找',
  nextBit: (bit: number) => `下一个 ${bit}`,
  perRow: '每行',
  cellsTitle: '格子带 0 / 1 数字，适合逐位看小值',
  blocksTitle: '只画色块，适合看分布与「整体偏了一格」',
  totalSize: (bytes: number, bits: number) => `共 ${count(bytes)} B · ${count(bits)} bit`,
  /** 只有一个窗口时：1 的个数 / 总位数 */
  ones: (ones: number, bits: number) => `1 的个数 {b}${count(ones)}{/b} / ${count(bits)}`,
  prevWindow: '上一个窗口',
  nextWindow: '下一个窗口',
  windowRange: (index: number, total: number, from: number, to: number) =>
    `窗口 ${count(index)} / ${count(total)} · 字节 ${count(from)}–${count(to)}`,
  windowOnes: (ones: number, bits: number) => `本窗口 {b}${count(ones)}{/b} / ${count(bits)}`,
  /** 全量计数的结果，接在窗口计数后面 */
  full: (ones: number) => `全量 {b}${count(ones)}{/b}`,
  fullChunked: (ones: number) => `全量 {b}${count(ones)}{/b}（分块计数）`,
  fullIncomplete: (ones: number) => `全量 {b}${count(ones)}{/b}（计数不完整）`,
  chunkProgress: (done: number) => `正在分块计数 ${count(done)} 块`,
  chunkProgressOf: (done: number, total: number) => `正在分块计数 ${count(done)} / ${count(total)} 块`,
  countAll: '全量计数',
  countChunkedTitle: '按 1 MiB 分块对整个值计数，可取消',
  countSingleTitle: '对整个值执行 BITCOUNT，O(N)',

  /* ── 网格、悬停与详情：`offset` 不翻译，其余是逐项的读数标签 ── */
  empty: '值是空的，没有可显示的位。',
  byte: '字节',
  index: '下标',
  mask: '掩码',
  value: '值',
  currentValue: '当前值',
  sameAs: '等价于',
  setTo: (bit: number) => `置为 ${bit}`,

  /* ── 底部行 ── */
  outsideValue: (size: string, maxOffset: string, offset: number, extended: string) =>
    `当前 ${size}（最大 offset ${maxOffset}）。offset ${count(offset)} 在值之外，写入会补零扩展到 {b}${extended}{/b}`,
  extendAndSet: '扩展并置为 1',
  resumeFind: '继续查找',
  readonlyTag: '只读会话：可查看，不可写入',
  readonlyTitle: '只读会话：可查看与查找，不可写入',
  hints: '单击选中 · 方向键移动 · Space 翻转',
  perWindow: '每窗口',

  /* ── 动作的结果（底部行与通知） ── */
  was: (bit: number) => `→ 原值 ${bit}`,
  wasMismatch: (bit: number) => `→ 原值 ${bit}，与显示的不一致：这一位被别处改过，已重读当前窗口`,
  written: '已写入',
  undo: '撤销',
  writeFailed: '写入失败',
  undone: '已撤销',
  undoFailed: '撤销失败',
  jumped: (offset: number, byte: number) => `已跳到 offset ${count(offset)}（字节 ${count(byte)}）`,
  extendTitle: (size: string) => `把值扩展到 ${size}？`,
  extendBody: (offset: number, current: string, next: string) =>
    `offset ${count(offset)} 在当前值（${current}）之外。SETBIT 会把值补零扩展到 ${next}：服务端一次分配这么多内存，执行期间阻塞其他命令。扩展之后撤销只能清掉这一位，不能把值缩回去。`,
  extendConfirm: '扩展并写入',
  extendedNote: (from: string, to: string) => `→ 值从 ${from} 扩展到 ${to}`,
  extended: (size: string) => `已扩展到 ${size}，扩展不能撤销`,
  cancelled: '已取消',
  foundLocally: (bit: number) => `下一个 ${bit} 在当前窗口内，本地命中，未发命令`,
  atEnd: (bit: number) => `已到值的末尾，之后没有 ${bit}`,
  searching: (fromByte: number) => `正在从字节 ${count(fromByte)} 起查找…`,
  found: (bit: number, offset: number, byte: number) =>
    `→ 下一个 ${bit} 在 offset ${count(offset)}（字节 ${count(byte)}）`,
  notWithinLimit: (bit: number, lastByte: number) => `→ 之后 16 MiB 内没有 ${bit}（查到字节 ${count(lastByte)}）`,
  noneAfter: (bit: number) => `→ 之后没有 ${bit}`,
  countCancelled: '已取消全量计数',
  countFailed: '全量计数失败',
  chunkedIncomplete: (failed: number) => `分块计数完成，${count(failed)} 块失败，结果不完整`,
  chunkedDone: (chunks: number) => `分块计数完成：${count(chunks)} 块，每块 1 MiB`,
  singleWindow: (size: string) => `值只有 ${size}，整个值就是一个窗口`,

  /* ── `lib/bitmap.ts` 的跳转框校验 ── */
  offsetNotInteger: '请输入非负整数 offset',
  offsetTooLarge: (max: number) => `超出 SETBIT 的上限：offset 最大 ${count(max)}`,
} as const

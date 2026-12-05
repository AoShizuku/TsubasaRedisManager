import { count } from '../helpers'

/** HyperLogLog 查看器。 */
export default {
  /* ── 工具条与 PFADD ── */
  add: '添加',
  addPlaceholder: '添加元素，回车提交 · PFADD',
  addUnavailable: 'PFADD 不可用',
  addBlockedCorrupted: '该值未通过 HyperLogLog 校验，无法添加元素',
  added: '已添加，基数已变化',
  addedUnchanged: '已添加，基数未变化（元素可能已计入）',
  addFailed: '添加失败',
  validationFailed: '校验失败',
  readdHint: '已计入的元素重复添加不会改变计数',

  /* ── 仪表盘 ── */
  estimated: '估算基数',
  stdError: '标准误差 ±0.81%',
  approx: (n: number) => `约 ±${count(n)}`,
  /** 「为什么没有成员表」 */
  note:
    'HyperLogLog 以 16,384 个概率寄存器估算去重计数，{b}不存储元素本身{/b} —— 无法列出、检索或删除已计入的成员，因此这里没有成员表。合并多个 HLL 请在 CLI 中使用 {code}PFMERGE{/code}。',
  rejectedTitle: '服务端拒绝按 HyperLogLog 计数',
  rejectedBody:
    '头部带有 HYLL 魔数，但数据未通过服务端校验 —— 该值可能已被其他客户端截断或改写。以下按原始字节只读显示。',

  /* ── 结构查看器 ── */
  structTitle: '结构与原始字节',
  structLoadFailed: '结构读取失败',
  viewParsed: '解析',
  viewRaw: '原始',
  header: '头部 · 16 B',
  magic: '魔数',
  denseDesc: '· 定长寄存器阵列',
  sparseDesc: '· 变长操作码流',
  reserved: '保留',
  allZero: '全零 ✓',
  cachedCard: '基数缓存',
  u64le: 'u64 小端 =',
  staleBit: '失效位（最高 bit）=',
  cacheStale: '1 · 缓存不可信',
  cacheValid: '0 · 缓存可信',
  registerLength: '寄存器区长度',
  expected: (size: string) => `应为 ${size}`,
  headerInvalid: '头部未通过校验 —— 这可能不是 HyperLogLog，请看原始字节。',
  registerArea: '寄存器区',
  sparseRegion: (size: string, registers: number) => `${size} 操作码流 · 展开为 ${count(registers)} 寄存器`,
  missingRegisters: (n: number) => `缺失 ${count(n)} 个寄存器`,
  nonzero: '非零寄存器',
  max: '最大',
  mean: '平均',
  brightness: '亮度 = 寄存器值，0 为纯黑',
  lowFillHint: '基数远小于寄存器数，以纯黑为主是正常的；亮点 = 被命中的寄存器，应均匀散布',
  healthHint: '均匀噪点即健康；大块纯色或条纹是损坏的形状',
  hatched: (n: number) => `斜纹带 = 截断缺失的 ${count(n)} 个寄存器`,
  /** 三字节跨界示意的列头，列宽很窄 */
  byteN: (index: number) => `字节 ${index}`,
  registerN: (index: number) => `寄存器 ${index}`,
  packing: '每 3 字节装 4 个寄存器，边界每 24 bit 才对齐一次 —— hex 在这里天然不可读',
  unexpandable: '寄存器无法展开（sparse 操作码损坏或长度异常），请看原始字节。',
  rawMore: (rest: string, total: string) => `… 后续 ${rest} 未显示（共 ${total}）`,

  /* ── 状态行 ── */
  rawShown: (shown: string, total: string) => `显示前 ${shown} / 共 ${total}`,
  noSave: '查看器不提供保存 —— 改写原始字节请使用 CLI（GET / SET）',
  pfcountNote: 'PFCOUNT · 打开与刷新时执行',
  cacheNote: '计数会刷新服务端头部的 8 字节基数缓存：物理字节可能变化，逻辑值不变',
  readonlyTag: '只读会话：可计数，不可添加',
} as const

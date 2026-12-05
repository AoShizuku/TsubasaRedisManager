import { count } from '../helpers'

/**
 * Key 浏览器标签页。
 *
 * 条目里 `{b}…{/b}`、`{code}…{/code}` 括起的一段由 `MarkedText` 单独排版（加粗的数字、等宽的命令名），
 * 整句仍是一个条目；译文原样保留这对标记，位置随语序走。
 */
export default {
  columns: {
    type: '类型',
    memory: '内存',
    encoding: '编码',
  },
  newKey: '新建 Key',
  patternPlaceholder: 'MATCH 模式，例如 cache:page:*',
  scan: '扫描',
  scanning: '扫描中…',
  scanFailed: '扫描失败',
  analysisMode: '分析模式',
  /** 分析模式开关旁的成本提示 */
  analysisCost: '每 key 额外一次查询',
  /** 工具条上的已加载数；没扫完带 `+` */
  keyCount: (n: number, complete: boolean) => `${count(n)}${complete ? '' : '+'} 个 Key`,
  analyzing: (done: number, total: number) => `正在分析 ${count(done)} / ${count(total)}`,
  memoryUnavailable:
    '这个服务端没有返回 {code}MEMORY USAGE{/code}，内存列因此为空 —— 常见原因是 ACL 限制或 {code}rename-command{/code}。 需要内存数据请用标签栏的「内存分析」，它走的是后端任务管线。',
  empty: '当前筛选下没有 Key',
  menu: {
    cloneKey: '克隆 Key…',
    newKey: '新建 Key…',
  },
  /** 勾选后浮出的操作条 */
  selection: {
    count: (n: number) => `已选 {b}${count(n)}{/b} 个 Key`,
    scope: (rows: number) => `仅限已加载的 ${count(rows)} 行`,
    export: '导出…',
    setTtl: '设置 TTL…',
    delete: '删除…',
  },
  readonlyHint: '该连接为只读模式',
  /** 底部状态栏 */
  sortScope: (loaded: number, complete: boolean) =>
    `排序只作用于已加载的 {b}${count(loaded)}{/b} 个 Key${complete ? '' : '，扫描尚未完成'}`,
} as const

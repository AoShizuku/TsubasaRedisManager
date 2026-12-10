import { count } from '../helpers'

/**
 * JSON 查看器：树的行、宽对象、本地筛选、面包屑、值抽屉。
 * 节点种类（object / array / string / number / boolean / null）是 JSON 的词，不翻译，不在这里。
 */
export default {
  /** 根节点在树里与面包屑上的名字 */
  root: '根',
  /** 空字符串的字段名：什么都不显示会像是漏了一格 */
  emptyName: '（空名）',
  /** 计数量词，见 doc/frontend/i18n.md「术语表」 */
  size: {
    fields: (n: number) => `${count(n)} 字段`,
    items: (n: number) => `${count(n)} 项`,
  },
  /** 超过成员值上限、没随窗口取回的字符串 */
  notFetched: '过大，未取回',

  /** 行状态 */
  state: {
    missing: '已不在',
    missingTitle: '展开之后，这个节点被别处删掉了',
    stale: '已过时',
    staleTitle: '读取的过程中这个节点被别处改过，对不上的值没有显示。刷新后重新读取。',
    unaddressable: '无法按路径访问',
    unaddressableTitle:
      '服务端不认由这个字段名拼出的路径，或者名字首尾是空白（有的服务端会把它悄悄修剪成另一个名字），无法单独读取它',
  },

  /** 菜单、按钮与提示 */
  copyPath: '复制路径',
  pathCopied: '已复制路径',
  refreshNode: '刷新此节点',
  refreshFailed: '刷新节点失败',
  loadFailed: '读取 JSON 失败',
  reload: '重新读取',

  /** 宽对象：字段数超过默认门槛，没有列出名单 */
  wide: {
    summary: (n: number) => `共 ${count(n)} 个字段，超过默认上限，没有列出名单`,
    forceList: '仍然列出',
    forceFailed: '列出字段名单失败',
    openByName: '按名称打开…',
  },
  openByName: {
    title: '按名称打开字段',
    label: '字段名',
    missing: (name: string) => `没有名为 ${name} 的字段`,
    failed: '打开字段失败',
  },

  /** 对象下面的本地筛选行 */
  filter: {
    placeholder: (n: number) => `在 ${count(n)} 个字段名中筛选`,
    matched: (n: number, total: number) => `匹配 ${count(n)} / ${count(total)}`,
  },

  /** 值抽屉 */
  drawer: {
    root: '根节点',
    field: (name: string) => `字段 ${name}`,
    item: (index: number) => `第 ${index} 项`,
    select: '选中一个节点查看它的值',
    container: '对象与数组在树里展开查看',
    pending: '正在读取这个节点…',
    missing: '这个节点已经不在了',
    stale: '这个节点已过时，刷新后再看',
    unaddressable: '无法按路径访问这个字段（服务端不认这个路径，或名字首尾是空白），读不到它的值',
  },
} as const

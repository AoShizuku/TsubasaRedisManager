import { count } from '../helpers'

/** 侧栏：连接列表、Key 树、搜索与扫描。 */
export default {
  /** 侧栏顶部标题 */
  connections: '连接',
  newConnection: '新建连接',
  reloadConnections: '重新读取连接列表',
  settings: '设置',
  modes: {
    tree: '树形',
    list: '列表',
  },
  compactPaths: '紧凑路径：把只有一个子节点的层级合并成一行',
  rescanDb: '重新扫描当前数据库',
  search: {
    clearScope: '清除前缀作用域',
    placeholderInPrefix: '在此前缀下搜索',
    placeholderInDb: (db: number) => `在 db${db} 中搜索 Key`,
    placeholderNoDb: '先打开一个数据库',
  },
  /** 搜索框尾部按钮与「已达上限」行的 tooltip，后面跟着等宽的模式 */
  viewInBrowser: '在 Key 浏览器中查看',
  /** 漏斗弹层 */
  scanOptions: {
    title: '扫描选项',
    perBatch: '每批',
    treeNodeLimit: '树节点上限',
    indentGuides: '缩进参考线',
    treeTtl: '在树里显示 TTL',
    treeTtlCost: '每个 key 多一条 TTL 命令，与 TYPE 同批 pipeline',
    note: '改动会在下次扫描时生效。',
  },
  deleteKey: {
    readonly: '该连接为只读模式，无法删除',
    title: '删除 Key',
    body: '删除后无法恢复。',
    binaryDetail: (key: string) => `${key}（二进制）`,
  },
  /** 连接行上的小标；只读用 `common.readonly` */
  tags: {
    cluster: '集群',
    sentinel: '哨兵',
  },
  /** 连接、DB、namespace、key 行的右键菜单 */
  menu: {
    collapse: '折叠',
    connectAndExpand: '连接并展开',
    editConnection: '编辑连接…',
    disconnect: '断开',
    deleteConnection: '删除连接',
    newKey: '新建 Key…',
    openInBrowser: '在 Key 浏览器中打开',
    cli: '命令行',
    export: '导出…',
    import: '导入…',
    rescan: '重新扫描',
    closeDb: '关闭此数据库',
    copyKeyName: '复制 Key 名',
    copyBase64: '复制为 base64',
    cloneKey: '克隆 Key…',
    newKeyInPrefix: '在此前缀下新建 Key…',
    searchHere: '在此搜索',
    scanPrefix: '扫描此前缀',
    /** 与只导一个 key 的「导出…」区分开 */
    exportPrefix: '导出此前缀…',
    copyPrefix: '复制前缀',
    bulkSetTtl: '批量设置 TTL…',
    bulkDelete: '批量删除…',
  },
  /** 写操作因只读置灰时的 title */
  readonlyHint: '该连接为只读模式',
  importReadonlyHint: '该连接为只读模式，无法导入',
  /** 「扫描此前缀」禁用的原因 */
  scanPrefixBlocked: {
    searching: '搜索进行中，先退出搜索',
    scanning: '该前缀正在扫描',
    complete: '该前缀已扫描完整',
  },
  /** `N+` 计数的 tooltip：可点时多一句发现路径，不可点时只陈述事实 */
  partialCount: {
    clickable: '扫描未完成，实际数量可能更多。点击扫描此前缀。',
    static: '扫描未完成，实际数量可能更多',
  },
  /** 搜索态置顶行的徽标 */
  exactMatch: '精确命中',
  /** 浏览态底部行。`ratio` 是已格式化的「N」或「N / DBSIZE」 */
  more: {
    scanning: '正在扫描…',
    treeLimit: (ratio: string) => `已达树节点上限（${ratio}），继续加载`,
    loadMore: (ratio: string) => `加载更多（已加载 ${ratio}）`,
  },
  /** 搜索态底部行。`progress` 是 `formatApproxPercent` 格式化好的近似进度，不可用时为 null */
  searchStatus: {
    running: (found: number, progress: string | null) =>
      `已找到 ${count(found)} 个 · 扫描中…${progress === null ? '' : ` ${progress}`}`,
    /** 达上限：`text` 之后紧跟一个可点的 `link`，链接必须在句末 —— 侧栏窄时只截 `text` */
    limited: {
      text: (limit: number) => `已达上限（${count(limit)}），请细化模式，或`,
      link: '在 Key 浏览器中查看',
    },
    cancelled: (found: number) => `已找到 ${count(found)} 个 · 已取消`,
    failed: (found: number) => `已找到 ${count(found)} 个 · 扫描失败`,
  },
  /** 提示行（`SidebarRow` 的 `hint`） */
  hints: {
    connecting: '正在连接…',
    noMatch: '没有匹配的 Key',
    emptyDb: '这个数据库是空的',
  },
  toasts: {
    connectFailed: (name: string) => `连接 ${name} 失败`,
    openDbFailed: (db: number) => `打开 db${db} 失败`,
    openDatabaseFailed: '打开数据库失败',
    deleteConnectionBody: '连接配置与保存在系统密钥链里的密码都会被删除。服务端的数据不受影响。',
    connectionDeleted: '连接已删除',
    deleteConnectionFailed: '删除连接失败',
    copied: '已复制',
  },
} as const

/** 多个界面共用的按钮、状态与连接词。只放真正跨界面通用的；某个界面专用的放它自己的命名空间。 */
export default {
  ok: '确定',
  cancel: '取消',
  save: '保存',
  delete: '删除',
  close: '关闭',
  edit: '编辑',
  open: '打开',
  copy: '复制',
  refresh: '刷新',
  retry: '重试',
  continue: '继续',
  stop: '停止',
  /** 打开导出对话框：Key 树的右键菜单、Key 浏览器的勾选操作条。 */
  export: '导出…',
  /** 这一次扫到上限还没找到，接着往下找（位图找位、按闲置筛选待确认消息）。 */
  keepSearching: '继续查找',
  loading: '加载中…',
  processing: '处理中…',
  loadMore: '加载更多',
  clearSelection: '取消选择',
  saved: '已保存',
  deleted: '已删除',
  copied: '已复制',
  saveFailed: '保存失败',
  deleteFailed: '删除失败',
  copyFailed: '复制失败',
  loadFailed: '读取失败',
  binary: '二进制',
  readonly: '只读',
  noExpiry: '不过期',

  /* ── 只读与集群的说明 ── */
  /** 写操作因只读置灰时的 title。 */
  readonlyConnection: '该连接为只读模式',
  /** 集群下 DB 只能选 db0 时的旁注（连接对话框、克隆 Key 的目标）。 */
  clusterDbOnly: '集群模式只有 db0',
  /** 导入入口因只读置灰时的 title（标签栏的 `+` 菜单、侧栏的右键菜单）。 */
  importReadonly: '该连接为只读模式，无法导入',

  /* ── 入口按钮：新建连接（侧栏、空白页）、设置（侧栏、标题栏） ── */
  newConnection: '新建连接',
  settings: '设置',

  /** 对话框表单的「目标」分节：操作作用或写入的 key（新建 / 克隆 Key、Stream 与消费组的对话框）。 */
  target: '目标',

  /* ── Key 的操作：Key 树、Key 浏览器的右键菜单与 Key 标签页共用 ── */
  newKey: '新建 Key…',
  cloneKey: '克隆 Key…',
  copyKeyName: '复制 Key 名',
  copyBase64: '复制为 base64',

  /* ── 删除确认框 ── */
  /** 删除单个 key（Key 树、Key 标签页）。 */
  deleteKeyTitle: '删除 Key',
  /** 删除类确认框的正文。 */
  deleteIrreversible: '删除后无法恢复。',
  /** 确认框里的 key 名：二进制 key 的转义写法后面注明（删除 key、位图扩展）。 */
  binaryKeyDetail: (label: string) => `${label}（二进制）`,

  /* ── 连接词 ── */
  /** 并列项之间的分隔。 */
  listSeparator: '、',
  /** 两个完整句子连写时的间隔：中文句号后不空格。 */
  sentenceGap: '',
  /** 一句话后面接上原因或原文，如「保存失败：…」。 */
  withDetail: (message: string, detail: string) => `${message}：${detail}`,
} as const

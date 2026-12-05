import { count } from '../helpers'

/**
 * 标题栏、标签栏、状态栏、空白页与通用组件（确认框、值编辑框、通知、数据表），
 * 以及 store 里产生的提示（标签页、会话、任务、克隆）。
 */
export default {
  /** 打开连接失败的 toast 标题，`name` 是连接名；原因在 toast 的详情里。 */
  connectionFailed: (name: string) => `${name} 连接失败`,
  /** 新建标签页、导入导出时还没有作用域：一个会话都没开（标签栏的 `+` 菜单与快捷键）。 */
  openDbFirst: '请先在左侧打开一个数据库',
  /** 没有活动会话时状态栏的占位、`+` 菜单底部的作用域。 */
  notConnected: '未连接',

  titleBar: {
    /** 命令面板还没做，入口先占住 */
    commandPaletteSoon: '命令面板将在后续版本提供',
    commandPalette: '搜索命令、连接与 Key',
    settings: '设置',
    minimize: '最小化',
    restore: '向下还原',
    maximize: '最大化',
  },

  /** 非 key 标签页的类型词：标题是「类型 · 作用域」（`tabs.ts` 的 `kindLabel`），要短。 */
  tabKind: {
    browser: 'Key 浏览器',
    cli: 'CLI',
    monitor: 'Monitor',
    pubsub: '订阅',
    memory: '内存分析',
  },
  /** 标签页本身：标题的占位、悬停提示、右键菜单 */
  tab: {
    /** 会话已经不在时作用域的占位，不让标题变成裸 id */
    disconnected: '已断开',
    close: '关闭标签页',
    /** 预览页悬停提示的最后一行 */
    previewHint: '预览页 · 双击固定',
    keepOpen: '固定此标签页',
    closeOthers: '关闭其他',
    closeRight: '关闭右侧',
    closeAll: '全部关闭',
  },
  /** 标签栏的 `+` 菜单；空白页底部的提示条复用其中几项。 */
  newTab: {
    title: '新建标签页',
    browser: 'Key 浏览器',
    cli: '命令行',
    monitor: 'Monitor',
    pubsub: '订阅 (Pub/Sub)',
    memory: '内存分析',
    import: '导入…',
    importReadonly: '该连接为只读模式，无法导入',
    /** 菜单底部，后面跟着等宽的作用域 */
    scope: '新标签页作用域',
  },
  splitViewSoon: '分割视图将在后续版本提供',

  /** 未选中任何实例时的主区 */
  idle: {
    hint: '从左侧选择一个连接，或新建一个。',
    recent: '最近打开',
    noConnections: '还没有连接',
    newConnection: '新建连接',
    /** 从「最近打开」连接失败的 toast，原因接在后面 */
    connectFailed: '连接失败',
  },
  /** 标签页还开着、它的会话已经关掉 */
  sessionClosed: {
    title: '连接已关闭',
    body: '这个标签页所属的会话已经断开。',
  },

  status: {
    cluster: '集群',
    scanning: (n: number) => `扫描中 ${count(n)}`,
    /** 扫描未完成时计数是部分值，带 `+` */
    keyCount: (n: number, complete: boolean) => `${count(n)}${complete ? '' : '+'} 个 Key`,
    scanMore: '继续扫描下一批',
    runningTasks: (n: number) => `${count(n)} 个后台任务`,
    /** 任务按钮的 title，`label` 是 `taskType` 里的任务名 */
    stopTask: (label: string) => `停止${label}`,
    stopTaskFailed: '停止任务失败',
    /** 菜单名；新建 / 克隆 Key 对话框的提示里引用了它（`keyWrite.runningHint`） */
    cloneTasks: '克隆任务',
    openMemoryBrowser: '按内存占用打开 Key 浏览器',
    refreshMemory: '刷新内存读数',
  },
  /**
   * 状态栏任务条上的任务名，键是后端的任务类型（`TaskSummary.taskType`）。
   * 认不出的类型原样显示，见 `StatusBar.vue` 的 `taskLabel`。
   */
  taskType: {
    load_all_keys: '加载全部 Key',
    search_keys: '搜索 Key',
    batch_delete: '批量删除',
    batch_ttl: '批量设置 TTL',
    // 试算是独立的任务类型。共用「批量删除」那一行的话，点一下试算就会看到
    // 「批量删除 正在运行」—— 那一秒用户会以为自己点错按钮把库删了
    batch_delete_dry_run: '批量删除（试算）',
    batch_ttl_dry_run: '批量设置 TTL（试算）',
    memory_analysis: '内存分析',
    monitor: 'Monitor',
    subscribe: '订阅',
    psubscribe: '订阅',
    import_keys: '导入 Key',
    import_commands: '导入命令',
    export_keys: '导出 Key',
    clone_key: '克隆 Key',
    bitcount: '位图计数',
  },

  /** 克隆结束的通知（`stores/clones.ts`）；取消用 `tasks.clone.cancelled`。 */
  clone: {
    done: (target: string) => `已克隆至 ${target}`,
    /** 失败与待确认：后面接上阶段说明 */
    failed: (target: string) => `克隆至 ${target}`,
  },
  /** 任务的终态汇总没有带回消息时的兜底（`stores/sessions.ts`、`stores/tasks.ts`） */
  taskFault: {
    searchFailed: '搜索任务失败',
    prefixScanFailed: '前缀扫描任务失败',
    /** 等不到终态事件、去后端查时任务已经不在了 */
    statusLost: '任务状态已不可查',
  },

  /** `VirtualTable` 复选框列的表头 */
  selectAllLoaded: '全选/全不选已加载的行',
} as const

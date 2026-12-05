import { count } from '../helpers'

/**
 * Stream 查看器：消息、新增、裁剪、删除。
 *
 * 句内标记（`{b}…{/b}` 加粗、`{code}…{/code}` 等宽、`{input}` 输入框）在渲染时由 `lib/inlineMarks.ts` 拆开。
 */
export default {
  tabs: {
    entries: '条目',
    groups: '消费组',
  },
  toolbar: {
    newestFirst: '最新在前',
    oldestFirst: '最早在前',
    loaded: (loaded: number) => `已加载 ${count(loaded)}`,
    loadedOfTotal: (loaded: number, total: number) => `已加载 ${count(loaded)} / 共 ${count(total)}`,
    trim: '裁剪…',
    add: '追加消息',
  },
  /** 写入口在只读会话下置灰时的说明 */
  readonlyHint: '该连接为只读模式',
  emptyStream: '空 Stream（key 仍存在）',
  loadFailed: '读取条目失败',
  columns: {
    fields: '字段',
    fieldCount: '字段数',
  },
  drawer: {
    title: '条目详情',
    entry: (id: string) => `条目 ${id}`,
    entryField: (id: string, field: string) => `条目 ${id} · ${field}`,
    field: '字段',
    value: '值',
    size: '大小',
  },
  bulk: {
    selected: (n: number) => `已选 {b}${count(n)}{/b} 条`,
    scope: (loaded: number) => `仅限已加载的 ${count(loaded)} 条`,
  },
  /** 对话框表单的小节与读数 */
  target: '目标',
  refsSection: '消费组里的引用',
  entryCount: (n: number) => `${count(n)} 条`,
  /** 删除类操作的消费组警告：不带句末标点，用到它的句子自己接 */
  pendingWarning: {
    unknown: '消费组信息读取失败，无法确认是否会影响待确认消息',
    dangling: (groups: number, entries: number) =>
      `${count(groups)} 个消费组共有 ${count(entries)} 条待确认消息，删除后它们会悬空`,
  },
  /** 写了几条：删除勾选、按策略删除、裁剪共用 */
  deleted: (n: number) => `已删除 ${count(n)} 条消息`,
  /** 确认框与对话框里的 ID 清单：开头几个，后面写还剩几条 */
  idsPreviewMore: (head: string, more: number) => `${head}  …另 ${count(more)} 条`,
  delete: {
    title: '删除消息',
    submit: (n: number) => `删除 ${count(n)} 条消息`,
    submitUpTo: (n: number) => `删除至多 ${count(n)} 条消息`,
    tooMany: (max: number) => `一次最多删除 ${count(max)} 条消息`,
    tooManyHint: '请减少勾选，或用「裁剪…」按范围删除。',
    irreversible: '删除后无法恢复。',
    irreversibleWithWarning: (warning: string) => `删除后无法恢复。${warning}。`,
    /** XDEL 返回数小于勾选数：差额已经被别处删掉 */
    othersGone: (n: number) => `另外 ${count(n)} 条已经不存在，可能刚被别处删除。`,
    /** XDELEX 之后的通知正文：几条因为还有引用没删、几条已不存在；都是 0 时不会用到 */
    outcomeDetail: (kept: number, missing: number) =>
      (kept ? `${count(kept)} 条还有消费组没读到或没确认，按策略保留。` : '') +
      (missing ? `${count(missing)} 条已经不存在，可能刚被别处删除。` : ''),
    warning: (warning: string, option: string) => `${warning}。要连引用一起移除，选「${option}」。`,
    entries: '消息',
    footer: '删除后无法恢复',
    deleting: '删除中…',
    /** 页脚命令形状里 ID 清单的占位 */
    idsArg: (n: number) => `<${count(n)} 个 ID>`,
  },
  add: {
    title: '追加消息',
    idHint: '* 由服务端生成。显式 ID 必须大于该 Stream 生成过的最大 ID，已删除的条目也算。',
    fields: '字段',
    rowsHint: (maxRows: number, maxMiB: number) =>
      `字段允许重名，至少一行，最多 ${count(maxRows)} 行，合计不超过 ${maxMiB} MiB`,
    footer: '追加到 Stream 末尾；Key 不存在时会新建',
    submit: '追加',
    added: '已追加消息',
  },
  trim: {
    title: '裁剪 Stream',
    warning: (warning: string, option: string) => `${warning}。要连引用一起移除，选「${option}」`,
    length: '当前长度',
    lengthFailed: '读取失败',
    lengthLoading: '读取中…',
    strategy: '方式',
    /** `label` 是单选的无障碍名，`input` 是输入框的 */
    maxLen: {
      label: '保留最新',
      input: '保留条数',
      sentence: '保留最新 {input} 条，删除更早的',
    },
    minId: {
      label: '删除早于',
      input: '最小保留 ID',
      sentence: '删除早于 {input} 的条目',
      placeholder: '<毫秒>-<序号>',
    },
    nothingToDelete: '当前长度不超过保留条数，不会删除任何条目',
    /** MAXLEN 的试算；`skipsUnacked`（acked 策略）时接上一句说明 */
    willDelete: (n: number, upTo: boolean, skipsUnacked: boolean) =>
      `将删除${upTo ? '最多' : ''} {b}${count(n)}{/b} 条` +
      (skipsUnacked ? ' ；还有消费组没确认的跳过，裁剪后可能仍多于保留条数' : ''),
    lengthUnknown: '当前长度未知，无法试算删除条数',
    minIdNote: '早于该 ID 的条目全部删除，该 ID 本身保留。不试算条数。',
    earliestLoaded: (id: string) => `已加载范围内最早的是 {code}${id}{/code}。`,
    precision: '精度',
    approximate: '近似裁剪（{code}~{/code}）',
    approximateNote: '服务端只按整个内部节点删除，实际删除数可能少于试算，也可能为 0。',
    exactNote: '精确删除到指定位置。',
    footer: '删除的条目不可恢复',
    submit: {
      minId: '删除早于该 ID 的全部条目',
      maxLen: '删除超出保留条数的条目',
      likelyNothing: '裁剪（预计不删除）',
      nothing: '裁剪（不会删除任何条目）',
      oldestUpTo: (n: number) => `删除最早的至多 ${count(n)} 条`,
      oldest: (n: number) => `删除最早的 ${count(n)} 条`,
    },
    nothingDeleted: '裁剪完成，没有删除任何条目',
  },
  /** 条目页的三种引用策略（XDELEX、XTRIM）：选项名与选项下面的一句后果 */
  refPolicy: {
    keepRef: {
      label: '只删条目，保留引用',
      effect: '与 XDEL 相同：消费组待确认列表里对它们的引用留着，消费者之后认领到的是空条目。',
    },
    delRef: {
      label: '删除条目，并移除所有消费组里的引用',
      effect: '各消费组待确认列表里对它们的引用一并移除：没处理完的这些消息不会再投递，也不会悬空。',
    },
    acked: {
      label: '只删所有消费组都已确认的',
      effect: '还有消费组没读到或没确认的条目跳过、不删，其余照删。',
    },
  },
  /** 前端的格式校验（`streamWrite.ts`） */
  validate: {
    idFormat: 'ID 格式应为 <毫秒>-<序号>，两段都是非负整数',
    idFormatOrMs: 'ID 格式应为 <毫秒> 或 <毫秒>-<序号>，两段都是非负整数',
    idPartTooLarge: (max: string) => `ID 的每一段不能超过 ${max}`,
    xaddIdEmpty: '请输入 ID；填 * 由服务端生成',
    idZero: 'ID 必须大于 0-0',
    idEmpty: '请输入 ID',
    maxLenEmpty: '请输入要保留的条数',
    maxLenFormat: '保留条数必须是非负整数',
    maxLenTooLarge: (max: string) => `保留条数不能超过 ${max}`,
    fieldCount: (max: number) => `消息需要 1 至 ${count(max)} 个字段`,
  },
} as const

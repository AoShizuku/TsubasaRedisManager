import { count } from '../helpers'

/**
 * 新建 / 克隆 Key 对话框（`KeyWriteDialog`）、字节输入格（`KeyBytesInput`）、
 * 行编辑（`ByteRowsEditor`，Stream 追加消息也用）与提交前的校验（`lib/keyCreation.ts`）。
 */
export default {
  titleCreate: '新建 Key',
  titleClone: '克隆 Key',
  /** 表单分节的小标题。「过期时间」一节用 `t.ttl.heading`。 */
  section: {
    source: '来源',
    target: '目标',
    content: '初始内容',
    after: '完成后',
    task: '克隆任务',
  },
  sourceHint: '复制执行时服务端的完整数据，未保存的编辑内容不会包含在副本中。',
  connection: '连接',
  currentConnection: '当前连接',
  connectionHint: '目标收到完整数据后校验序列化格式。同名或不兼容时停止。',
  db: '数据库',
  targetDb: '目标数据库',
  clusterDbOnly: '集群模式只有 db0',
  keyName: 'Key 名',
  binaryNamePlaceholder: '新的 Key 名（文本）',
  binaryNameHint: '源 Key 是二进制，目标名不能沿用，请输入文本 Key 名。',
  emptyNameHint: '当前名称为空字符串，将创建空名称 Key。',
  type: '类型',
  initialValue: '初始值',
  streamHint: '作为第一条消息写入，ID 由服务端生成',
  rowsHint: (max: number) => `至少一行，最多 ${count(max)} 行`,
  preserveSame: '保留源 Key 的到期时刻（永久 Key 仍为永久）',
  preserveCross: '保留剩余有效期，扣除传输耗时（永久 Key 仍为永久）',
  /** 「完成后」一节的勾选项。 */
  openAfter: '打开副本',
  status: '状态',
  runningHint: '可关闭此窗口，稍后从状态栏「克隆任务」查看结果。',
  sourceClosed: '源会话已关闭，请重新连接。',
  targetReadonly: '目标会话为只读，无法写入。',

  /* 页脚 */
  checkTarget: '检查目标 Key',
  openExisting: '打开已有 Key',
  openCopy: '打开副本',
  noOverwrite: '目标已有同名 Key 时停止，不覆盖已有数据',
  stopClone: '停止克隆',
  background: '后台运行',
  clone: '克隆',
  createAndOpen: '创建并打开',

  stopFailed: '停止克隆失败',
  filteredHint: '列表保留当前筛选条件；如未显示新 Key，请按完整 Key 名搜索',
  created: '已创建 Key',

  /** 提交失败时横幅里的说明。 */
  error: {
    sourceClosed: '源会话已关闭，请重新连接',
    invalidDb: '目标数据库无效',
    chooseConnection: '请选择目标连接',
    targetClosed: '目标会话已关闭，请重新连接后查看 Key',
    targetMissing: '目标 Key 当前不存在。可重新提交；若先前请求稍后完成，同名保护会阻止覆盖。',
    targetExists: '目标 Key 已存在，请打开检查内容；无法仅凭存在判断是否由本次操作创建。',
    targetReadonly: '目标数据库会话为只读，无法写入',
    /** `detail` 是错误原文。 */
    writtenRefreshFailed: (detail: string) => `Key 已写入，但界面刷新失败，请打开目标检查。${detail}`,
    uncertain: (detail: string) => `结果待确认，请先检查目标 Key。${detail}`,
  },

  /** 提交前的校验（`lib/keyCreation.ts`）。 */
  invalid: {
    base64: 'Base64 内容无效，请检查输入',
    rowCount: (max: number) => `初始内容需要 1 至 ${count(max)} 行`,
    duplicateField: '字段重复，请保留每个字段的一份初始值',
    duplicateMember: '成员重复，请检查初始内容',
    score: (row: number) => `第 ${row} 行的 score 无效`,
    ttl: '请输入有效的过期时间，相对时间必须大于零',
  },

  /** 字节输入格（`KeyBytesInput`）。`label` 是这一格的无障碍名称，如「字段 1」。 */
  bytes: {
    formatLabel: (label: string) => `${label}输入格式`,
    textTitle: '按 UTF-8 文本输入，点击改为 Base64',
    base64Title: '按 Base64 输入，点击改为 UTF-8 文本',
    convertFailed: '内容无法转换，请检查 Base64；非 UTF-8 字节请保留 Base64 格式',
  },

  /** 行编辑（`ByteRowsEditor`）。`row` 从 1 数起。 */
  rows: {
    field: '字段',
    value: '值',
    member: '成员',
    fieldN: (row: number) => `字段 ${row}`,
    valueN: (row: number) => `值 ${row}`,
    memberN: (row: number) => `成员 ${row}`,
    remove: (row: number) => `移除第 ${row} 行`,
    add: '添加一行',
  },
} as const

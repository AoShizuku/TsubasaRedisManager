import { count } from '../helpers'

/**
 * TTL chip、TTL 编辑（`TtlModePicker` 的模式、单位、预设，条件 flag，草稿校验）、Hash 字段 TTL
 * （单元格、批量对话框、新增字段对话框、结局提示）。批量设置 key 的 TTL 在 `batch`。
 *
 * 句中要加粗的读数用 `{b}…{/b}` 标出，渲染时由 `MarkedText` 拆段；不加粗的地方用 `stripMarks` 去掉标记
 * （标记见 `src/i18n/marks.ts`）。
 */
export default {
  /** popover 标题、表单分节的小标题。 */
  heading: '过期时间',
  readonlyTitle: '该连接为只读模式，无法修改过期时间',
  editTitle: '点击修改过期时间',
  /** `at` 是格式化好的绝对时刻。 */
  expiresAt: (at: string) => `到期于 {b}${at}{/b}`,
  keyWillPersist: '该 Key 将不再过期',
  apply: '应用',
  updated: '过期时间已更新',
  updateFailed: '设置过期时间失败',

  /** `TtlModePicker`。「不过期」用 `t.common.noExpiry`。 */
  mode: {
    relative: '相对',
    relativeAria: '相对过期时间',
    absolute: '绝对',
    absoluteAria: '绝对过期时间',
    presets: '快捷',
  },
  /** 单位下拉，按 `TTL_UNITS` 的 `name` 取。 */
  unit: {
    second: '秒',
    minute: '分',
    hour: '时',
    day: '天',
  },
  /** 快捷预设的按钮，按 `TTL_PRESETS` 的 `unit` 取。 */
  preset: {
    minute: (amount: number) => `${amount}分`,
    hour: (amount: number) => `${amount}时`,
    day: (amount: number) => `${amount}天`,
  },

  /** 条件 flag。选项按 `TTL_CONDITIONS` 的 `value` 取；flag 本身（`NX` …）不翻译。 */
  condition: {
    heading: '条件',
    always: '总是设置',
    nx: '仅当前没有过期时间时设置',
    gt: '仅当会延长现有过期时间时设置',
    lt: '仅当会缩短现有过期时间时设置',
    /** `command` 是 `PERSIST` / `HPERSIST`。 */
    none: (command: string) => `${command} 没有条件参数`,
  },

  /** 草稿哪里不对（`ttlDraftProblem`）。 */
  problem: {
    tooShort: '过期时间至少 1 秒',
    notFuture: '绝对时刻必须晚于当前时间',
    pastYear9999: '过期时间不能晚于 9999 年',
  },

  /** Hash 字段 TTL：单元格与结局提示（`lib/hashFieldTtl.ts`）。 */
  field: {
    heading: '字段过期时间',
    editTitle: '点击修改该字段的过期时间',
    willPersist: '该字段将不再过期',
    expired: '已过期',
    removed: '已移除过期时间',
    alreadyPersistent: '该字段本来就不过期',
    conditionNotMet: '条件不满足，过期时间未修改',
    deleted: '字段已被删除',
    deletedDetail: '设定的到期时刻已经过去，服务端当即删除了这个字段',
    missing: '字段已不存在',
    missingDetail: '它可能已经过期，或被别的客户端删除',
    /** 批量结局汇总（`summarizeFieldTtlOutcomes`），各项用 `separator` 连起来，零项省略。 */
    summary: {
      applied: (n: number) => `已设置 ${count(n)}`,
      removed: (n: number) => `已移除过期时间 ${count(n)}`,
      conditionNotMet: (n: number) => `条件不满足 ${count(n)}`,
      alreadyPersistent: (n: number) => `本来就不过期 ${count(n)}`,
      deleted: (n: number) => `到期已删除 ${count(n)}`,
      missing: (n: number) => `已不存在 ${count(n)}`,
      separator: '，',
      missingDetail: '已不存在的字段：它可能已经过期，或被别的客户端删除',
    },
  },

  /** 给勾选的字段批量设置过期时间（`HashFieldTtlDialog`）。 */
  fieldDialog: {
    title: '设置字段过期时间',
    scope: '范围',
    fields: '字段',
    selected: (n: number) => `已勾选 ${count(n)} 个字段`,
    loadedOnly: '仅限已加载的字段',
    remove: '移除过期时间',
    submit: '设置过期时间',
    /** `span` 是格式化好的时长。 */
    submitImminent: (n: number, span: string) => `设置过期时间（${count(n)} 个字段将在 ${span}内消失）`,
    /** `problem` 是 `ttl.problem` 里的一句。 */
    pastMeansDelete: (problem: string, n: number) => `${problem} —— 这等于立即删除${count(n)} 个字段`,
    willPersist: (n: number) => `${count(n)} 个字段将不再过期`,
    willExpire: (n: number, at: string) => `${count(n)} 个字段将于 {b}${at}{/b} 过期`,
  },

  /** 新增 Hash 字段（`HashFieldAddDialog`）。 */
  addField: {
    title: '新增字段',
    field: '字段',
    value: '值',
    persistHint: '字段不过期；若同名字段已存在，只更新值，保留它原有的过期时间',
    saving: '保存中…',
  },
} as const

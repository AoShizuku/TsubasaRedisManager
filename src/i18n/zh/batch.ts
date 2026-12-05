import { count } from '../helpers'

/** 受影响的 Key：数量未知（模式未试算）时不编数字。 */
const keys = (n: number | null) => (n === null ? '匹配的 Key' : `${count(n)} 个 Key`)

/**
 * 批量删除（`BatchDeleteDialog`）、批量设置 TTL（`BatchTtlDialog`）与作用范围（`KeyScopePicker`，导出也用）。
 * 过期时间的模式、条件 flag 在 `ttl`。
 *
 * 句中要加粗的数字、时刻用 `{b}…{/b}` 标出，渲染时由 `MarkedText` 拆段（标记见 `src/i18n/marks.ts`）。
 * 参数 `affected` 是受影响的 Key 数，null = 模式未试算、数量未知。
 */
export default {
  scope: {
    heading: '作用范围',
    selected: (n: number) => `已选中的 {b}${count(n)}{/b} 个 Key`,
    noneSelected: '（没有勾选任何 Key）',
    pattern: '匹配模式',
    patternPlaceholder: '例如 cache:page:*',
    estimated: (n: number) => `试算命中 {b}${count(n)}{/b} 个 Key`,
    unknown: '数量未知，执行中可随时在状态栏停止',
  },

  dryRun: '试算',
  dryRunIncomplete: '试算未完成',
  dryRunFailed: '试算失败',

  delete: {
    title: '批量删除 Key',
    dryRunTitle: '扫一遍但不删任何东西，只数出会删掉多少个 Key',
    /** 模式恰好是 `*`：说的是清空哪个 DB，而不是一个数字。 */
    wipeDb: (db: number) => `删除 db${db} 的全部 Key`,
    wipeCurrentDb: '删除 当前 DB 的全部 Key',
    allMatching: '删除匹配的全部 Key（数量未知）',
    submit: (n: number) => `删除 ${count(n)} 个 Key`,
    /** 命令预览里模式还空着时的占位。 */
    patternPlaceholder: '<模式>',
    warning: '这些 Key 会被立即删除，不可撤销',
    failed: '批量删除失败',
    stopped: (n: number) => `已停止，已删除 ${count(n)} 个 Key`,
    done: (n: number) => `已删除 ${count(n)} 个 Key`,
  },

  ttl: {
    title: '批量设置过期时间',
    dryRunTitle: '扫一遍但不改任何东西，只数出会影响多少个 Key',
    persist: '取消过期时间',
    submit: '设置 TTL',
    /** `span` 是格式化好的时长。 */
    submitImminent: (affected: number | null, span: string) => `设置 TTL（${keys(affected)}将在 ${span}内消失）`,
    /** `problem` 是 `ttl.problem` 里的一句。 */
    pastMeansDelete: (problem: string, affected: number | null) => `${problem} —— 这等于立即删除${keys(affected)}`,
    willPersist: (affected: number | null) => `${keys(affected)}将不再过期`,
    willExpire: (affected: number | null, at: string) => `${keys(affected)}将于 {b}${at}{/b} 过期`,
    failed: '批量设置过期时间失败',
    stopped: (n: number) => `已停止，已设置 ${count(n)} 个 Key`,
    /** 完成时的汇总各项，用 ` · ` 连起来，零项省略。 */
    doneSet: (n: number) => `已设置 ${count(n)} 个`,
    doneUnchanged: (n: number) => `未变更 ${count(n)} 个`,
    doneFailed: (n: number) => `失败 ${count(n)} 个`,
  },
} as const

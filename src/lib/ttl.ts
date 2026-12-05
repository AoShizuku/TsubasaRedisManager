import { computed, onScopeDispose, ref, watch, type Ref } from 'vue'
import { toDateTimeLocalValue } from './format'
import { t } from '@/i18n'

/**
 * TTL 本地倒计时。
 *
 * 不轮询服务端：每秒对每个打开的 key 发一次 TTL，开十个标签页就是 10 rps 的
 * 无谓流量，跨时区 / 时钟漂移时反而更不准。
 *
 * 用 performance.now() 这种单调时钟而不是 Date.now()，
 * 系统时间被调整时倒计时才不会跳变。
 */
export function useTtlCountdown(source: Ref<number | null>, onExpire?: () => void) {
  const base = ref<number | null>(null)
  const stampedAt = ref(0)
  const tick = ref(performance.now())
  let timer: number | undefined

  function stop() {
    window.clearInterval(timer)
    timer = undefined
  }

  /** 当前剩余秒数。-1 永不过期、-2 key 不存在，两者原样透传。 */
  const remaining = computed<number | null>(() => {
    if (base.value === null) return null
    if (base.value < 0) return base.value
    const elapsed = Math.floor((tick.value - stampedAt.value) / 1000)
    return Math.max(0, base.value - elapsed)
  })

  watch(
    source,
    (value) => {
      base.value = value
      stampedAt.value = performance.now()
      tick.value = stampedAt.value
      stop()
      // 只有真在倒数的 key 才需要每秒重绘；-1 / -2 是静态的
      if (value !== null && value > 0) {
        timer = window.setInterval(() => {
          tick.value = performance.now()
          if (remaining.value === 0) {
            stop()
            onExpire?.()
          }
        }, 1000)
      } else if (value === 0) {
        // 服务端的 TTL 是四舍五入的秒数：0 = key 还在，但剩不到 500ms。
        // 它不会再倒数，只能交给调用方去确认是不是已经没了
        onExpire?.()
      }
    },
    { immediate: true },
  )

  onScopeDispose(stop)

  return { remaining }
}

export type TtlMode = 'persist' | 'relative' | 'absolute'

/**
 * 条件 flag（key 级看能力 expireConditions；Hash 字段的 HEXPIRE 从一开始就带这组 flag，
 * 随 hashFieldTtl 一起可用）。单 key / 单字段编辑用不上，批量必须有 ——
 * 见 doc/frontend/batch.md「条件 flag」。
 *
 * `xx` 声明了但界面上没放：它的语义（只改已经有 TTL 的）在批量场景里
 * 没有明确的用途，而多一个选项就多一次误选。要用再放。
 */
export type TtlCondition = 'nx' | 'xx' | 'gt' | 'lt'

/* 下面三张表只放数据；文案在渲染时按 value / name / unit 从 `t.ttl` 取（doc/frontend/i18n.md「文案必须在渲染时取」）。 */

/** 选项文案：`t.ttl.condition[value]`。 */
export const TTL_CONDITIONS = [
  { value: 'nx', flag: 'NX' },
  { value: 'gt', flag: 'GT' },
  { value: 'lt', flag: 'LT' },
] as const

/** 单位文案：`t.ttl.unit[name]`。 */
export const TTL_UNITS = [
  { value: 1, name: 'second' },
  { value: 60, name: 'minute' },
  { value: 3600, name: 'hour' },
  { value: 86400, name: 'day' },
] as const

/** 按钮文案：`t.ttl.preset[unit](amount)`。 */
export const TTL_PRESETS = [
  { seconds: 300, amount: 5, unit: 'minute' },
  { seconds: 3600, amount: 1, unit: 'hour' },
  { seconds: 86400, amount: 1, unit: 'day' },
  { seconds: 604800, amount: 7, unit: 'day' },
  { seconds: 2592000, amount: 30, unit: 'day' },
] as const

/**
 * 三个模式直接对应三条命令。
 *
 * `preview` 是要**显示**给用户的那条命令 —— 这个工具的调性应该是
 * "把 Redis 的真相摊给你看"，而不是包一层黑箱。但真正执行的是
 * `redis_set_key_ttl`：命令由后端拼，前端只给模式和数值。
 * 显示真相不等于由前端来发命令，这两件事在 v0.1 被混为一谈了。
 */
export function ttlCommandFor(
  mode: TtlMode,
  key: string,
  seconds: number,
  absoluteMs: number,
  condition?: TtlCondition | null,
): { value: number | null; preview: string } {
  return buildTtlCommand('', mode, key, seconds, absoluteMs, condition, '')
}

/**
 * Hash 字段版本：`HEXPIRE key <s> [NX|GT|LT] FIELDS n f…` / `HEXPIREAT …` / `HPERSIST key FIELDS n f…`。
 * 条件 flag 在 `FIELDS` 之前。字段多于 3 个时只列前 3 个再接 `…` —— 这是预览，不是要执行的参数；
 * 真正执行的是 `redis_set_hash_field_ttl`，字段按原始字节送。见 doc/frontend/ttl.md「Hash 字段 TTL」。
 */
export function hashFieldTtlCommandFor(
  mode: TtlMode,
  key: string,
  fields: readonly string[],
  seconds: number,
  absoluteMs: number,
  condition?: TtlCondition | null,
): { value: number | null; preview: string } {
  const shown = fields.slice(0, 3).join(' ')
  const tail = ` FIELDS ${fields.length}${shown ? ` ${shown}` : ''}${fields.length > 3 ? ' …' : ''}`
  return buildTtlCommand('H', mode, key, seconds, absoluteMs, condition, tail)
}

/** key 级与字段级只差命令前缀和尾巴；数值换算与 flag 位置只写这一份。 */
function buildTtlCommand(
  prefix: '' | 'H',
  mode: TtlMode,
  key: string,
  seconds: number,
  absoluteMs: number,
  condition: TtlCondition | null | undefined,
  tail: string,
): { value: number | null; preview: string } {
  // PERSIST 没有条件 flag，所以后缀只拼给另外两个模式
  const flag = condition
    ? ` ${TTL_CONDITIONS.find((item) => item.value === condition)?.flag ?? condition.toUpperCase()}`
    : ''
  switch (mode) {
    case 'persist':
      return { value: null, preview: `${prefix}PERSIST ${key}${tail}` }
    case 'relative':
      return { value: seconds, preview: `${prefix}EXPIRE ${key} ${seconds}${flag}${tail}` }
    case 'absolute': {
      const unix = Math.floor(absoluteMs / 1000)
      return { value: unix, preview: `${prefix}EXPIREAT ${key} ${unix}${flag}${tail}` }
    }
  }
}

/**
 * 编辑中的 TTL。
 *
 * 单位与数值分开存（而不是只存换算好的秒数）是因为界面要把用户填的东西
 * 原样显示回去 —— 填 `1 天` 不该在重绘后变成 `86400 秒`。
 */
export interface TtlDraft {
  mode: TtlMode
  amount: number
  unit: number
  /** datetime-local 的值 */
  absolute: string
}

/**
 * 按当前实际 TTL 建一份草稿。
 *
 * `current` 是该 key 的剩余秒数（-1 永不过期、null 未知）；批量场景没有
 * 「当前值」这回事，传 null 即可。
 */
export function newTtlDraft(current: number | null): TtlDraft {
  const live = current !== null && current >= 0
  return {
    mode: live ? 'relative' : 'persist',
    amount: live ? current : 86400,
    unit: 1,
    absolute: toDateTimeLocalValue(new Date(Date.now() + Math.max(current ?? 0, 60) * 1000)),
  }
}

/**
 * 草稿哪里不对，没问题时为 null。纯函数，`nowMs` 由调用方给 —— 提交时要拿当下时刻再判一次。
 *
 * - 相对：校验**原始输入**。`v-model.number` 清空数值框给的是 `''` 不是 NaN，`'' * 60 = 0`，
 *   再经 `seconds` 的 `Math.max(1, …)` 就成了 1 秒 —— 不在这里拦，清空的框会被当成「1 秒后过期」发出去。
 * - 绝对：过去的时刻 = 立即删除，不能悄悄通过。
 * - `maxUnix`：结果时刻的上限（unix 秒）。只有 Hash 字段有这条（后端 `MAX_FIELD_EXPIRY_UNIX`），key 级不传。
 */
export function ttlDraftProblem(draft: TtlDraft, nowMs: number, maxUnix?: number | null): string | null {
  let atUnix: number
  switch (draft.mode) {
    case 'persist':
      return null
    case 'relative': {
      const amount: unknown = draft.amount
      if (typeof amount !== 'number' || !Number.isFinite(amount) || amount * draft.unit < 1) {
        return t.ttl.problem.tooShort
      }
      atUnix = Math.floor(nowMs / 1000) + Math.floor(amount * draft.unit)
      break
    }
    case 'absolute': {
      const ms = new Date(draft.absolute).getTime()
      if (!Number.isFinite(ms) || ms <= nowMs) return t.ttl.problem.notFuture
      atUnix = Math.floor(ms / 1000)
      break
    }
  }
  if (maxUnix != null && atUnix > maxUnix) return t.ttl.problem.pastYear9999
  return null
}

/**
 * 从草稿算出要发给后端的东西，以及界面要显示的换算结果。
 *
 * `TtlChip`（单 key popover）与 `BatchTtlDialog`（批量 modal）共用这一份。
 * 两边各算一遍的话，「秒还是毫秒、从现在算还是从纪元算」这类错误迟早
 * 只在其中一边被修掉。
 */
export function useTtlDraft(draft: Ref<TtlDraft>, options: { maxUnix?: number } = {}) {
  const seconds = computed(() => Math.max(1, Math.floor(draft.value.amount * draft.value.unit)))
  const absoluteMs = computed(() => new Date(draft.value.absolute).getTime())

  /**
   * 草稿的问题（文案），没问题为 null。`Date.now()` 不是响应式的：这里的判断只随输入变化重算，
   * 停在那里不动时绝对时刻可能悄悄滑到过去 —— 提交前用 `problemNow()` 再判一次。
   */
  const problem = computed(() => ttlDraftProblem(draft.value, Date.now(), options.maxUnix))
  const invalid = computed(() => problem.value !== null)
  const problemNow = () => ttlDraftProblem(draft.value, Date.now(), options.maxUnix)

  /**
   * 无论用哪种输入方式，都要能给出换算后的绝对时刻。
   * TTL 最常见的翻车是单位和基准搞混 —— 给一个人类可读的结果时刻，
   * 这类错误直接归零。见 doc/frontend/ttl.md「底部永远显示换算出的绝对时刻」。
   * 相对值输入无效时没有结果时刻（否则清空的框会显示成「1 秒后」）。
   */
  const resultAt = computed<Date | null>(() => {
    if (draft.value.mode === 'persist') return null
    if (draft.value.mode === 'relative' && problem.value !== null) return null
    const ms = draft.value.mode === 'relative' ? Date.now() + seconds.value * 1000 : absoluteMs.value
    return Number.isFinite(ms) ? new Date(ms) : null
  })

  /** 发给后端的 value：相对是秒数、绝对是 unix 时间戳、不过期是 null。 */
  const value = computed(
    () => ttlCommandFor(draft.value.mode, '', seconds.value, absoluteMs.value).value,
  )

  return { seconds, absoluteMs, resultAt, problem, invalid, problemNow, value }
}

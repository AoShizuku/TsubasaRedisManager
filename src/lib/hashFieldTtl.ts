import { onScopeDispose, ref, watch, type Ref } from 'vue'
import { formatTtl, ttlState, type TtlState } from './format'
import type { TtlMode } from './ttl'
import type { HashFieldTtlOutcome } from '@/types/ipc'
import { t } from '@/i18n'

/**
 * Hash 字段 TTL 的读数与结局文案。见 doc/frontend/ttl.md「Hash 字段 TTL」。
 *
 * 和 key 级的 `useTtlCountdown` 是同一套思路（本地递减、单调时钟、不轮询），
 * 区别只在规模：一张表上千行，每行一个定时器不可接受，所以整张表共用一个 tick，
 * 每行只记「取回的秒数」与「取回的时刻」，渲染时现算。
 */

/**
 * 字段到期时刻的上限：9999-12-31 23:59:59 UTC 的 unix 秒，与后端 `MAX_FIELD_EXPIRY_UNIX` 同值。
 * 超出的会被后端拒绝；三个字段 TTL 入口（单元格、批量、新增）提前禁用并说明。key 级没有这条。
 */
export const MAX_FIELD_EXPIRY_UNIX = 253_402_300_799

/** 一行字段的 TTL 读数。`at` 是这一页数据到达时的 `performance.now()`。 */
export interface FieldTtlStamp {
  /** 后端随页带回的剩余秒数；null / 缺省 = 没取 */
  ttl: number | null | undefined
  at: number
}

/**
 * 当前剩余秒数。null = 没取；-1 不过期、-2 已不存在，原样透传；正数按经过的时间本地递减，到 0 为止。
 *
 * 经过时间先夹到非负：新一页进来时共享的 `now` 可能还停在上一次 tick，
 * 比这一页的到达时刻早，不夹的话剩余秒数会比服务端给的还多。
 */
export function fieldTtlRemaining(ttl: number | null | undefined, at: number, now: number): number | null {
  if (ttl === null || ttl === undefined) return null
  if (ttl < 0) return ttl
  const elapsed = Math.max(0, Math.floor((now - at) / 1000))
  return Math.max(0, ttl - elapsed)
}

/**
 * 最后一个还在倒数的字段归零的时刻（单调时钟毫秒），没有在倒数的字段时为 null。
 * 共享 tick 只在 `now` 早于它时运行 —— 只跟数据变化重算，不随每秒的 tick 遍历整张表。
 */
export function countdownDeadline(stamps: Iterable<FieldTtlStamp>): number | null {
  let latest: number | null = null
  for (const { ttl, at } of stamps) {
    if (ttl === null || ttl === undefined || ttl <= 0) continue
    const end = at + ttl * 1000
    if (latest === null || end > latest) latest = end
  }
  return latest
}

export interface FieldTtlView {
  /** 'unknown' = 没取到读数，显示 `—` */
  state: TtlState | 'unknown'
  text: string
}

/**
 * 单元格的状态与文案，沿用 key 级 chip 的 `ttlState` / `formatTtl`。
 * 唯一的差别是 -2：key 级的 -2 会把整个标签页换成失效态，字段级没有那一层，
 * 取页与取 TTL 之间消失的字段和本地倒数归零的字段一样显示「已过期」。
 */
export function fieldTtlView(remaining: number | null, soonThreshold: number): FieldTtlView {
  if (remaining === null) return { state: 'unknown', text: '—' }
  if (remaining === -2) return { state: 'gone', text: t.ttl.field.expired }
  return { state: ttlState(remaining, soonThreshold), text: formatTtl(remaining) }
}

/**
 * 整个查看器共用的 1 秒 tick（`performance.now()`）。
 *
 * 只在 `deadline` 之前运行：没有在倒数的字段就不起定时器，最后一个归零后自己停；
 * 作用域销毁（组件卸载）时停。不是每行一个 `setInterval`，也不轮询服务端。
 */
export function useCountdownClock(deadline: Ref<number | null>) {
  const now = ref(performance.now())
  let timer: number | undefined

  function stop() {
    window.clearInterval(timer)
    timer = undefined
  }

  watch(
    deadline,
    (until) => {
      stop()
      now.value = performance.now()
      if (until === null || now.value >= until) return
      timer = window.setInterval(() => {
        now.value = performance.now()
        if (now.value >= until) stop()
      }, 1000)
    },
    { immediate: true },
  )

  onScopeDispose(stop)
  return now
}

/* ── 结局文案 ─────────────────────────────────────────── */

export interface FieldTtlNotice {
  kind: 'ok' | 'warn' | 'info'
  text: string
  detail: string | null
}

/** 单个字段的结局。deleted / missing 要明确说出字段已经不在了。 */
export function fieldTtlOutcomeNotice(
  outcome: HashFieldTtlOutcome | undefined,
  mode: TtlMode,
): FieldTtlNotice {
  switch (outcome) {
    case 'applied':
      return { kind: 'ok', text: mode === 'persist' ? t.ttl.field.removed : t.ttl.updated, detail: null }
    case 'noTtl':
      return { kind: 'info', text: t.ttl.field.alreadyPersistent, detail: null }
    case 'conditionNotMet':
      return { kind: 'info', text: t.ttl.field.conditionNotMet, detail: null }
    case 'deleted':
      return { kind: 'warn', text: t.ttl.field.deleted, detail: t.ttl.field.deletedDetail }
    case 'missing':
    case undefined:
      return { kind: 'warn', text: t.ttl.field.missing, detail: t.ttl.field.missingDetail }
  }
}

/**
 * 批量的结局汇总：「已设置 12，条件不满足 3，已不存在 1」。
 *
 * 「已设置」总是写出来，其余零项省略。没改成的那部分必须说出来 ——
 * 勾了 16 个看到「已设置 12」会让人以为漏了 4 个，见 doc/frontend/batch.md「结果反馈」。
 */
export function summarizeFieldTtlOutcomes(
  outcomes: readonly HashFieldTtlOutcome[],
  mode: TtlMode,
): FieldTtlNotice {
  const count: Record<HashFieldTtlOutcome, number> = {
    applied: 0,
    conditionNotMet: 0,
    noTtl: 0,
    deleted: 0,
    missing: 0,
  }
  for (const outcome of outcomes) count[outcome] += 1

  const summary = t.ttl.field.summary
  const parts = [mode === 'persist' ? summary.removed(count.applied) : summary.applied(count.applied)]
  if (count.conditionNotMet) parts.push(summary.conditionNotMet(count.conditionNotMet))
  if (count.noTtl) parts.push(summary.alreadyPersistent(count.noTtl))
  if (count.deleted) parts.push(summary.deleted(count.deleted))
  if (count.missing) parts.push(summary.missing(count.missing))

  const gone = count.deleted + count.missing > 0
  return {
    kind: gone ? 'warn' : count.applied > 0 ? 'ok' : 'info',
    text: parts.join(summary.separator),
    detail: count.missing ? summary.missingDetail : null,
  }
}

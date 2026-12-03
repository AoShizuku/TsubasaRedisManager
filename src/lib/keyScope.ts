import type { RedisCommandArg } from '@/types/ipc'

/**
 * 作用范围：勾选来的显式列表，或一个匹配模式。批量 TTL、批量删除、导出共用这一套表达，
 * 界面是 `KeyScopePicker.vue`。见 doc/frontend/batch.md「作用范围」。
 */
export type KeyScope = 'keys' | 'pattern'

/** 这个作用范围能不能提交：显式列表至少勾了一个，模式 trim 之后非空。 */
export function scopeReady(scope: KeyScope, selectedCount: number, pattern: string): boolean {
  return scope === 'keys' ? selectedCount > 0 : pattern.trim().length > 0
}

/**
 * 会影响多少个 key。显式列表的数量是确定的；模式的数量只有试算过才知道，
 * 没试算（或者这个功能根本不试算）就是 null —— **不要编数字**。
 */
export function scopeAffected(
  scope: KeyScope,
  selectedCount: number,
  estimated: number | null,
): number | null {
  return scope === 'keys' ? selectedCount : estimated
}

/**
 * 任务参数里的 `keys` / `patterns` 两项。只填选中的那一种；模式原样使用，只 trim、不补 `*`
 * （doc/backend/tasks.md「模式原样」）。
 */
export function scopeTaskArgs(
  scope: KeyScope,
  keys: readonly string[],
  pattern: string,
): { keys: RedisCommandArg[]; patterns: string[] } {
  return {
    keys: scope === 'keys' ? keys.map((key) => ({ type: 'string' as const, value: key })) : [],
    patterns: scope === 'pattern' ? [pattern.trim()] : [],
  }
}

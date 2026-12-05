import { t } from '@/i18n'
import type { Capabilities, Capability, CapabilityId } from '@/types/ipc'

/**
 * 一项功能能不能用的那句话：功能名按 `id` 取，原因按后端给的 `reason` 措辞，
 * unknown 时按 `usable` 接上「照常尝试」或「按不支持处理」。见 doc/backend/capabilities.md。
 */
export function capabilityReasonText(id: CapabilityId, capability: Pick<Capability, 'reason' | 'usable'>): string {
  return t.capabilities.reason(t.capabilities.label[id], capability.reason, capability.usable)
}

/**
 * 功能被能力挡住时的原因，能用时为 null。
 *
 * 只看 `usable`：unknown 算不算能用由后端注册表的「未知时」策略决定，前端不再判一遍。
 * 判断依据只在后端，这里只负责措辞（`capabilityReasonText`）。
 *
 * 会话不在（null）时不挡 —— 那种情况下调用会以 connection_not_found 失败，由那条路径报。
 */
export function capabilityBlockedReason(
  capabilities: Capabilities | null | undefined,
  id: CapabilityId,
): string | null {
  const capability = capabilities?.[id]
  if (!capability || capability.usable) return null
  return capabilityReasonText(id, capability)
}

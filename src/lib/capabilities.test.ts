import { afterEach, describe, expect, it } from 'vitest'
import { setLocale } from '@/i18n'
import type { Capabilities, Capability, CapabilityReason } from '@/types/ipc'
import { capabilityBlockedReason, capabilityReasonText } from './capabilities'

const unsupported = (reason: CapabilityReason): Capability => ({ state: 'unsupported', usable: false, reason })
const unknown = (reason: CapabilityReason, usable: boolean): Capability => ({ state: 'unknown', usable, reason })

describe('能力原因的措辞', () => {
  afterEach(() => setLocale('zh-CN'))

  it('按 kind 出句子，功能名按 CapabilityId 取', () => {
    expect(
      capabilityReasonText(
        'expireConditions',
        unsupported({ kind: 'needsVersion', server: 'Redis 6.2.14', compatVersion: null, flavor: 'Redis', min: '7.0' }),
      ),
    ).toBe('Redis 6.2.14，条件设置需要 Redis 7.0 及以上')
    expect(capabilityReasonText('scripting', unsupported({ kind: 'commandMissing', command: 'EVAL' }))).toBe(
      '`EVAL` 不存在或已被改名，Lua 脚本不可用',
    )
    expect(
      capabilityReasonText('setKeepTtl', { usable: true, reason: { kind: 'commandListed', command: 'SET' } }),
    ).toBe('服务端提供 `SET`，保存时保留过期时间（KEEPTTL）可用')
  })

  it('兼容声明与真实版本不同时附在服务端标签后面', () => {
    expect(
      capabilityReasonText('expireConditions', {
        usable: true,
        reason: { kind: 'available', server: 'Valkey 8.1.10', compatVersion: '7.2.4' },
      }),
    ).toBe('Valkey 8.1.10（兼容声明 redis_version 7.2.4），条件设置可用')
  })

  it('unknown 时按 usable 接上策略', () => {
    expect(capabilityReasonText('scripting', unknown({ kind: 'probeDenied' }, true))).toBe(
      '`COMMAND` 被 ACL 拒绝，Lua 脚本是否可用无法确认，照常尝试，服务端不支持时会报错',
    )
    expect(capabilityReasonText('xackdel', unknown({ kind: 'probeDenied' }, false))).toBe(
      '`COMMAND` 被 ACL 拒绝，确认并删除（XACKDEL）是否可用无法确认，按不支持处理',
    )
    expect(
      capabilityReasonText(
        'expireConditions',
        unknown({ kind: 'flavorUnregistered', server: 'KeyDB 6.3.4', compatVersion: null }, false),
      ),
    ).toBe('KeyDB 6.3.4，条件设置是否可用无法确认，按不支持处理')
  })

  it('只有不能用时才给原因；会话不在时不挡', () => {
    const capabilities = {
      scripting: unknown({ kind: 'probeUnavailable' }, true),
      xnack: unsupported({ kind: 'rejectedAtRuntime' }),
    } as unknown as Capabilities
    expect(capabilityBlockedReason(capabilities, 'scripting')).toBeNull()
    expect(capabilityBlockedReason(capabilities, 'xnack')).toBe(
      '释放待确认消息（XNACK）被服务端拒绝（命令或参数不被识别），本会话内按不支持处理',
    )
    expect(capabilityBlockedReason(null, 'xnack')).toBeNull()
  })

  it('英文句子不出现 "capability"', () => {
    setLocale('en')
    const text = capabilityReasonText(
      'hashFieldTtl',
      unsupported({ kind: 'needsVersion', server: 'Valkey 8.1.10', compatVersion: '7.2.4', flavor: 'Valkey', min: '9.0' }),
    )
    expect(text).toBe('Hash field TTL requires Valkey 9.0 or later; this server is Valkey 8.1.10 (declares redis_version 7.2.4)')
    expect(capabilityReasonText('xackdel', unknown({ kind: 'probeUnavailable' }, false))).toBe(
      'Cannot tell whether acknowledging and deleting (XACKDEL) is available: `COMMAND INFO` is unavailable; treated as unsupported',
    )
    expect(text.toLowerCase()).not.toContain('capability')
  })
})

/**
 * 功能名与「功能不可用」的原因：按 `CapabilityId` 与 `CapabilityReason` 出句子。
 * 判断只在后端（doc/backend/capabilities.md），这里只管措辞。界面上不出现「能力」一词。
 */
import type { CapabilityId, CapabilityReason } from '@/types/ipc'

/** 功能名，嵌进原因的句子里。 */
const label = {
  expireConditions: '条件设置',
  setKeepTtl: '保存时保留过期时间（KEEPTTL）',
  scripting: 'Lua 脚本',
  xtrimMinId: '按 ID 裁剪（XTRIM MINID）',
  hashFieldTtl: 'Hash 字段过期时间',
  hashSetEx: '保存 Hash 字段时保留过期时间（HSETEX）',
  xautoclaim: '批量认领闲置消息（XAUTOCLAIM）',
  xnack: '释放待确认消息（XNACK）',
  xackdel: '确认并删除（XACKDEL）',
  streamRefPolicy: '按引用策略删除（KEEPREF / DELREF / ACKED）',
  xtrimRefPolicy: '按引用策略裁剪（KEEPREF / DELREF / ACKED）',
} as const satisfies Record<CapabilityId, string>

/** 「Valkey 8.1.10」；兼容声明与真实版本不同时附在括号里。 */
function server(name: string, compatVersion: string | null | undefined): string {
  return compatVersion ? `${name}（兼容声明 redis_version ${compatVersion}）` : name
}

/** 结论是 unknown 时，按 `usable`（注册表的「未知时」策略）接上怎么处理。 */
function unknown(why: string, usable: boolean): string {
  return usable ? `${why}，照常尝试，服务端不支持时会报错` : `${why}，按不支持处理`
}

export default {
  label,
  /** 一项功能为什么能用 / 不能用。`name` 是上面的功能名。 */
  reason: (name: string, reason: CapabilityReason, usable: boolean): string => {
    switch (reason.kind) {
      case 'commandListed':
        return `服务端提供 \`${reason.command}\`，${name}可用`
      case 'available':
        return `${server(reason.server, reason.compatVersion)}，${name}可用`
      case 'needsVersion':
        return `${server(reason.server, reason.compatVersion)}，${name}需要 ${reason.flavor} ${reason.min} 及以上`
      case 'commandMissing':
        return `\`${reason.command}\` 不存在或已被改名，${name}不可用`
      case 'versionUnreadable':
        return unknown(`读不到服务端版本（INFO 可能被 ACL 或 rename-command 拒绝），${name}是否可用无法确认`, usable)
      case 'flavorUnregistered':
        return unknown(`${server(reason.server, reason.compatVersion)}，${name}是否可用无法确认`, usable)
      case 'probeDenied':
        return unknown(`\`COMMAND\` 被 ACL 拒绝，${name}是否可用无法确认`, usable)
      case 'probeUnavailable':
        return unknown(`\`COMMAND INFO\` 不可用，${name}是否可用无法确认`, usable)
      case 'rejectedAtRuntime':
        return `${name}被服务端拒绝（命令或参数不被识别），本会话内按不支持处理`
      default:
        return `${name}不可用`
    }
  },
  /** 运行时降级那一次操作的报错：命令发出去了，被服务端以「不认识」拒绝。 */
  notExecuted: (name: string) => `${name}不被服务端支持，本次操作没有执行`,
} as const

import type { Messages } from '../types'
import type { CapabilityReason } from '@/types/ipc'

/** Feature names are lowercase so they read naturally mid-sentence; `sentence` capitalizes one at the start. */
const label: Messages['capabilities']['label'] = {
  expireConditions: 'conditional TTL',
  setKeepTtl: 'keeping the TTL on save (KEEPTTL)',
  scripting: 'Lua scripting',
  xtrimMinId: 'trimming by ID (XTRIM MINID)',
  hashFieldTtl: 'hash field TTL',
  hashSetEx: 'keeping field TTLs on save (HSETEX)',
  xautoclaim: 'auto-claiming idle entries (XAUTOCLAIM)',
  xnack: 'releasing pending entries (XNACK)',
  xackdel: 'acknowledging and deleting (XACKDEL)',
  streamRefPolicy: 'deleting by reference policy (KEEPREF / DELREF / ACKED)',
  xtrimRefPolicy: 'trimming by reference policy (KEEPREF / DELREF / ACKED)',
}

function sentence(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1)
}

function server(name: string, compatVersion: string | null | undefined): string {
  return compatVersion ? `${name} (declares redis_version ${compatVersion})` : name
}

function unknown(why: string, usable: boolean): string {
  return usable
    ? `${why}; trying anyway, and the server will return an error if it's unsupported`
    : `${why}; treated as unsupported`
}

const capabilities: Messages['capabilities'] = {
  label,
  reason: (name: string, reason: CapabilityReason, usable: boolean) => {
    switch (reason.kind) {
      case 'commandListed':
        return `${sentence(name)} is available: the server provides \`${reason.command}\``
      case 'available':
        return `${sentence(name)} is available on ${server(reason.server, reason.compatVersion)}`
      case 'needsVersion':
        return `${sentence(name)} requires ${reason.flavor} ${reason.min} or later; this server is ${server(reason.server, reason.compatVersion)}`
      case 'commandMissing':
        return `${sentence(name)} is unavailable: \`${reason.command}\` doesn't exist or has been renamed`
      case 'versionUnreadable':
        return unknown(
          `Can't tell whether ${name} is available: the server version is unreadable (INFO may be blocked by ACL or rename-command)`,
          usable,
        )
      case 'flavorUnregistered':
        return unknown(
          `Can't tell whether ${name} is available on ${server(reason.server, reason.compatVersion)}`,
          usable,
        )
      case 'probeDenied':
        return unknown(`Can't tell whether ${name} is available: \`COMMAND\` is denied by ACL`, usable)
      case 'probeUnavailable':
        return unknown(`Can't tell whether ${name} is available: \`COMMAND INFO\` is unavailable`, usable)
      case 'rejectedAtRuntime':
        return `The server rejected ${name} (unrecognized command or argument); treated as unsupported for this session`
      default:
        return `${sentence(name)} is unavailable`
    }
  },
  notExecuted: (name) => `The server doesn't support ${name}; nothing was done`,
}

export default capabilities

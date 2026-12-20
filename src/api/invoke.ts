import { invoke } from '@tauri-apps/api/core'
import { t } from '@/i18n'
import type { AppErrorPayload, ErrorArg } from '@/types/ipc'

type ErrorEntry = string | ((args: Record<string, ErrorArg>) => string)

/**
 * 按 code 从词典取句子、用 args 填空。认不出的 code（前端自己造的 `frontend.unexpected` 之类）
 * 显示 payload 里的 `message` 原文。见 doc/backend/ipc-contract.md「错误」。
 */
function errorMessage(payload: AppErrorPayload): string {
  const entries = t.errors as unknown as Record<string, ErrorEntry>
  // 只认自己的键：`toString` 之类原型上的名字不是 code
  if (!Object.prototype.hasOwnProperty.call(entries, payload.code)) return payload.message
  const entry = entries[payload.code]
  return typeof entry === 'function' ? entry(payload.args ?? {}) : entry
}

/**
 * 后端 AppError 序列化后就是 AppErrorPayload，Tauri 把它作为 reject 值抛出来。
 * 直接 catch 到的是个裸对象，不是 Error —— 既没有栈也不能被 instanceof 判别，
 * 所以这里统一包成 AppFault，让上层可以按 code 分支处理。
 *
 * `message` 在构造时按当前语言渲染好：已经产生的错误保持产生时的语言，不随切换追改。
 */
export class AppFault extends Error {
  readonly code: string
  readonly args: Record<string, ErrorArg>
  /** 外部原文；没有原文而有 `cause` 时，是引起它的那个错误的整句。 */
  readonly detail: string | null
  readonly recoverable: boolean
  /** 面向用户的一行说明：有 detail 时把它接在后面，否则只给 message。同 message，在构造时定型。 */
  readonly text: string

  constructor(payload: AppErrorPayload) {
    super(errorMessage(payload))
    this.name = 'AppFault'
    this.code = payload.code
    this.args = payload.args ?? {}
    this.detail = payload.detail ?? (payload.cause ? new AppFault(payload.cause).text : null)
    this.recoverable = payload.recoverable
    this.text = this.detail ? t.common.withDetail(this.message, this.detail) : this.message
  }
}

function isErrorPayload(value: unknown): value is AppErrorPayload {
  return (
    typeof value === 'object' &&
    value !== null &&
    typeof (value as AppErrorPayload).code === 'string' &&
    typeof (value as AppErrorPayload).message === 'string'
  )
}

/** 把任意 catch 到的东西转成 AppFault，调用点因此永远只需处理一种错误类型。 */
export function toFault(error: unknown): AppFault {
  if (error instanceof AppFault) return error
  if (isErrorPayload(error)) return new AppFault(error)
  if (error instanceof Error) {
    return new AppFault({
      code: 'frontend.unexpected',
      message: error.message,
      detail: null,
      recoverable: true,
    })
  }
  return new AppFault({
    code: 'frontend.unexpected',
    message: String(error),
    detail: null,
    recoverable: true,
  })
}

/** 所有 Tauri 调用的唯一入口。不要在别处直接 import invoke。 */
export async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args)
  } catch (error) {
    throw toFault(error)
  }
}

/** 只读连接拒绝写命令时的 code，界面上要区别于真正的失败。 */
export const READONLY_REJECTED = 'redis.readonly_write_rejected'
/** 会话已经不存在（连接被关掉、后端重启）。上层应当清理该连接的所有标签页。 */
export const CONNECTION_GONE = 'redis.connection_not_found'
/** 系统密钥链不可用：打开连接时弹临时凭据框，保存时降级为不存密码。 */
export const SECRET_UNAVAILABLE = 'connection_store.secret_unavailable'
/** 配置标记已保存但密钥链里找不到对应凭据：打开连接时弹临时凭据框。 */
export const SECRET_MISSING = 'connection_store.secret_missing'
/** SSH 隧道缺少密码或私钥（例如保存时密钥链不可用导致 SSH 密码未落盘）：打开连接时弹临时凭据框。 */
export const SSH_AUTH_REQUIRED = 'config.ssh_auth_required'

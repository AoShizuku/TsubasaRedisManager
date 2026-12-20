import { defineStore } from 'pinia'
import { ref } from 'vue'
import { toFault } from '@/api/invoke'
import { t } from '@/i18n'
import type { KeyScope } from '@/lib/keyScope'
import type { KeyId } from '@/lib/redisKey'
import type { SecretField, TransientSecrets } from '@/types/ipc'

export type ToastKind = 'ok' | 'warn' | 'danger' | 'info'

/**
 * 通知上的一个动作，目前只有位图翻转的「撤销」用它。
 * 点了就执行并关掉这条通知；没点就随通知一起过期 —— 撤销不是承诺，是顺手的出口。
 */
export interface ToastAction {
  label: string
  run: () => void
}

export interface Toast {
  id: number
  kind: ToastKind
  text: string
  detail: string | null
  action: ToastAction | null
}

export type SettingsSection =
  | 'general'
  | 'appearance'
  | 'editor'
  | 'security'
  | 'viewer'
  | 'formatter'
  | 'shortcuts'
  | 'about'

/**
 * 批量设置 TTL 对话框的目标。
 *
 * 两种作用范围对应两个入口：表格勾选来的显式列表、树里右键 namespace 拿到的
 * 匹配模式。见 doc/frontend/batch.md「两个入口」。
 */
export interface BatchTtlTarget {
  sessionId: string
  /** 勾选来的 key；从树进来时为空 */
  keys: KeyId[]
  /** 预填的匹配模式 */
  pattern: string
  /** 打开时先选中哪一种作用范围 */
  scope: KeyScope
}

/**
 * 批量删除对话框的目标。和 BatchTtlTarget 几乎同构 —— 两个功能共用同一套
 * 「作用范围」表达（显式列表 / 匹配模式），入口也是同两个。
 *
 * 只多一个 `prefix`：删除是唯一一个删完树上就该少一片的批量操作，
 * 而 TTL 改的 key 还在。
 */
export interface BatchDeleteTarget {
  sessionId: string
  /** 勾选来的 key；从树进来时为空 */
  keys: KeyId[]
  /** 预填的匹配模式 */
  pattern: string
  /** 打开时先选中哪一种作用范围 */
  scope: KeyScope
  /**
   * 删完要从树里裁掉的**字面前缀**（含尾随分隔符）。只有树入口有，表格入口传 null。
   *
   * 它不是 `pattern` 的副本：`pattern` 已经被 `matchPatternFor` 转义过，
   * 拿它去比字符串会把 `evil\[ab\]:` 当成真实前缀。裁树要的是转义前的字面值。
   */
  prefix: string | null
}

/**
 * 导出对话框的目标。作用范围与批量对话框同形（`KeyScopePicker`）：树的 namespace / DB 入口给模式，
 * key 行与表格勾选条给显式列表。见 doc/frontend/import-export.md「入口」。
 */
export interface ExportTarget {
  sessionId: string
  /** 显式列表；从 namespace / DB 进来时为空 */
  keys: KeyId[]
  /** 预填的匹配模式 */
  pattern: string
  /** 打开时先选中哪一种作用范围 */
  scope: KeyScope
}

/** 导入对话框的目标。导入改动的范围在读文件之前未知，所以只有会话。 */
export interface ImportTarget {
  sessionId: string
}

let toastId = 0

export type KeyWriteTarget =
  | { mode: 'create'; sessionId: string; prefix: string }
  | { mode: 'clone'; sessionId: string; key: KeyId; taskId?: string }

/** 临时凭据输入框的打开参数。秘密值绝不进 Pinia 状态，只经 Promise 返回调用方。 */
export interface SecretPromptOptions {
  connectionName: string
  reason?: string
  fields: SecretField[]
  missingField?: SecretField | null
}

export type SecretPromptState = SecretPromptOptions & {
  resolve: (value: TransientSecrets | null) => void
}

/** 对话框、通知这类跨组件的界面状态。 */
export const useUiStore = defineStore('ui', () => {
  const keyWriteDialog = ref<KeyWriteTarget | null>(null)
  function openCreateKey(sessionId: string, prefix = '') {
    keyWriteDialog.value = { mode: 'create', sessionId, prefix }
  }
  function openCloneKey(sessionId: string, key: KeyId, taskId?: string) {
    keyWriteDialog.value = { mode: 'clone', sessionId, key, taskId }
  }
  const toasts = ref<Toast[]>([])

  /** 打开连接对话框：null = 新建，字符串 = 编辑该 key。 */
  const connectionDialog = ref<{ open: boolean; key: string | null }>({ open: false, key: null })
  const settingsDialog = ref<{ open: boolean; section: SettingsSection }>({
    open: false,
    section: 'general',
  })

  function notify(
    kind: ToastKind,
    text: string,
    detail: string | null = null,
    action: ToastAction | null = null,
  ) {
    const id = (toastId += 1)
    toasts.value.push({ id, kind, text, detail, action })
    // 危险级别的消息不自动消失：用户需要时间读完错误详情。
    // 带动作的多留一会儿：读完再决定点不点「撤销」，4 秒不够
    if (kind !== 'danger') {
      window.setTimeout(() => dismiss(id), action ? 8000 : 4200)
    }
  }

  function runAction(toast: Toast) {
    dismiss(toast.id)
    toast.action?.run()
  }

  /** 统一的错误落地口：把 AppFault 的 code/detail 一并带给用户。 */
  function notifyError(error: unknown, prefix?: string) {
    const fault = toFault(error)
    notify('danger', prefix ? t.common.withDetail(prefix, fault.message) : fault.message, fault.detail)
    return fault
  }

  function dismiss(id: number) {
    toasts.value = toasts.value.filter((toast) => toast.id !== id)
  }

  /* 确认框。删除类操作走它，按钮用 Redis 红 —— 红色只留给品牌与危险。
     只有一个槽位：前一个还没答，新的又来了（两处几乎同时要确认），前一个按「取消」了结 ——
     不了结它，它的 Promise 永远不 resolve，调用方等在 await 上、busy 标志就此卡死。
     不排队：排在后面的确认框弹出来时，用户已经不记得它是哪一次点击要的；取消是安全的那一边，
     被顶掉的操作不执行，要做再点一次。 */
  const confirmState = ref<{
    open: boolean
    title: string
    body: string
    detail: string | null
    confirmText: string
    danger: boolean
  } | null>(null)
  let confirmResolve: ((value: boolean) => void) | null = null

  /** 文案由调用方在调用时取；`confirmText` 的默认值同样在调用时取。 */
  function confirm(options: {
    title: string
    body: string
    detail?: string
    confirmText?: string
    danger?: boolean
  }): Promise<boolean> {
    const superseded = confirmResolve
    confirmResolve = null
    superseded?.(false)
    confirmState.value = {
      open: true,
      title: options.title,
      body: options.body,
      detail: options.detail ?? null,
      confirmText: options.confirmText ?? t.common.ok,
      danger: options.danger ?? false,
    }
    return new Promise<boolean>((resolve) => {
      confirmResolve = resolve
    })
  }

  function resolveConfirm(value: boolean) {
    if (confirmState.value) confirmState.value.open = false
    confirmResolve?.(value)
    confirmResolve = null
  }

  /* 值编辑框。不用 window.prompt：Tauri 的 webview 对它的支持不一致，
     而且原生弹窗和整套视觉完全不搭。单槽位，被新的顶掉时按「取消」（null）了结，理由同确认框。 */
  const promptState = ref<{
    open: boolean
    title: string
    fields: Array<{ name: string; label: string; value: string; multiline?: boolean; mono?: boolean }>
    confirmText: string
    /** 字段下方的一句说明，例如保存会保留什么 */
    note: string | null
  } | null>(null)
  let promptResolve: ((value: Record<string, string> | null) => void) | null = null

  function prompt(options: {
    title: string
    fields: Array<{ name: string; label: string; value?: string; multiline?: boolean; mono?: boolean }>
    confirmText?: string
    note?: string | null
  }): Promise<Record<string, string> | null> {
    const superseded = promptResolve
    promptResolve = null
    superseded?.(null)
    promptState.value = {
      open: true,
      title: options.title,
      fields: options.fields.map((field) => ({ ...field, value: field.value ?? '' })),
      confirmText: options.confirmText ?? t.common.save,
      note: options.note ?? null,
    }
    return new Promise((resolve) => {
      promptResolve = resolve
    })
  }

  function resolvePrompt(value: Record<string, string> | null) {
    if (promptState.value) promptState.value.open = false
    promptResolve?.(value)
    promptResolve = null
  }

  /* 临时凭据输入框（密钥链不可用、凭据缺失，或用户手动「使用临时凭据连接」）。
     秘密值不落进 Pinia 状态：只由对话框局部 ref 持有，提交后直接经 Promise 交还调用方并立即清掉状态。
     单槽位，新的顶掉旧的时旧的按取消（null）了结，理由同确认框。 */
  const secretPromptState = ref<SecretPromptState | null>(null)

  function promptSecrets(options: SecretPromptOptions): Promise<TransientSecrets | null> {
    const superseded = secretPromptState.value?.resolve
    secretPromptState.value = null
    superseded?.(null)
    return new Promise<TransientSecrets | null>((resolve) => {
      secretPromptState.value = {
        connectionName: options.connectionName,
        reason: options.reason,
        fields: [...options.fields],
        missingField: options.missingField ?? null,
        resolve,
      }
    })
  }

  function resolveSecretPrompt(value: TransientSecrets | null) {
    const resolve = secretPromptState.value?.resolve
    secretPromptState.value = null
    resolve?.(value)
  }

  /* 批量设置 TTL。低频、高风险，所以是 modal 而不是单 key 那种 popover ——
     判据见 doc/frontend/batch.md「批量不是 for 循环」。 */
  const batchTtlDialog = ref<BatchTtlTarget | null>(null)

  function openBatchTtl(target: BatchTtlTarget) {
    batchTtlDialog.value = target
  }

  function closeBatchTtl() {
    batchTtlDialog.value = null
  }

  /* 批量删除。同样是 modal，判据同上：低频、高风险、**不可撤销** ——
     删掉的 key 没有任何办法找回来。低频所以弹一个框不烦人，高风险所以
     值得让用户停一下把作用范围看清楚。见 doc/frontend/batch.md「批量不是 for 循环」。 */
  const batchDeleteDialog = ref<BatchDeleteTarget | null>(null)

  function openBatchDelete(target: BatchDeleteTarget) {
    batchDeleteDialog.value = target
  }

  function closeBatchDelete() {
    batchDeleteDialog.value = null
  }

  /* 导入 / 导出。都是任务：对话框只负责选范围与文件，一启动就关，进度归状态栏。
     见 doc/frontend/import-export.md。 */
  const exportDialog = ref<ExportTarget | null>(null)

  function openExport(target: ExportTarget) {
    exportDialog.value = target
  }

  function closeExport() {
    exportDialog.value = null
  }

  const importDialog = ref<ImportTarget | null>(null)

  function openImport(target: ImportTarget) {
    importDialog.value = target
  }

  function closeImport() {
    importDialog.value = null
  }

  function openConnectionDialog(key: string | null = null) {
    connectionDialog.value = { open: true, key }
  }

  function closeConnectionDialog() {
    connectionDialog.value = { open: false, key: null }
  }

  function openSettings(section: SettingsSection = 'general') {
    settingsDialog.value = { open: true, section }
  }

  function closeSettings() {
    settingsDialog.value = { ...settingsDialog.value, open: false }
  }

  return {
    keyWriteDialog,
    openCreateKey,
    openCloneKey,
    toasts,
    connectionDialog,
    settingsDialog,
    batchTtlDialog,
    openBatchTtl,
    closeBatchTtl,
    batchDeleteDialog,
    openBatchDelete,
    closeBatchDelete,
    exportDialog,
    openExport,
    closeExport,
    importDialog,
    openImport,
    closeImport,
    confirmState,
    confirm,
    resolveConfirm,
    promptState,
    prompt,
    resolvePrompt,
    secretPromptState,
    promptSecrets,
    resolveSecretPrompt,
    notify,
    notifyError,
    dismiss,
    runAction,
    openConnectionDialog,
    closeConnectionDialog,
    openSettings,
    closeSettings,
  }
})

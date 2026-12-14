import { getCurrentWindow } from '@tauri-apps/api/window'
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog'
import { call } from './invoke'
import { localizeUpdateCheck } from './notices'
import type {
  CodecDecodeOptions,
  CodecDecodeResult,
  CodecDetectOptions,
  CodecDetectResult,
  CodecEncodeOptions,
  CodecEncodeResult,
  FormatterRunOptions,
  FormatterRunResult,
  ProtoFile,
  UpdateCheckOptions,
  UpdateCheckResult,
  WindowState,
} from '@/types/ipc'

/* ── 窗口 ─────────────────────────────────────────────── */
/* decorations 已关闭，标题栏是自绘的，窗口按钮都经这里。见 doc/frontend/window.md。 */

export function minimizeWindow(): Promise<void> {
  return call('native_minimize_window')
}

export function toggleMaximize(): Promise<void> {
  return call('native_toggle_maximize')
}

/**
 * 关闭窗口；最后一个窗口关掉后 Tauri 退出进程。用 `close()` 而不是加一条退出命令：
 * 关闭因此经过 `CloseRequested`，以后要在关闭前拦一下有地方接。
 * 要 `core:window:allow-close`，见 doc/frontend/window.md「关闭即退出」。
 */
export async function closeWindow(): Promise<void> {
  await getCurrentWindow().close()
}

export function getWindowState(): Promise<WindowState> {
  return call('native_get_window_state')
}

export function setZoomFactor(value: number): Promise<number> {
  return call('native_set_zoom_factor', { value })
}

/* ── 系统 ─────────────────────────────────────────────── */

/** 后端只放行 http/https，其余协议直接报错。 */
export function openExternal(url: string): Promise<void> {
  return call('native_open_external', { url })
}

/**
 * 用系统默认程序打开随包分发的第三方许可证全文。
 * 没有路径参数是有意的：路径由后端解析，前端给不了任意本地文件。
 */
export function openLicenses(): Promise<void> {
  return call('native_open_licenses')
}

/* ── 文件选择 ─────────────────────────────────────────── */
/* 系统文件对话框走官方 dialog 插件（capabilities/default.json 放行了 open / save）。
   组件只经这里，不直接 import 插件 —— src/api/ 是 Tauri 调用的唯一入口。 */

export interface FileFilter {
  name: string
  /** 不带点，如 `csv` */
  extensions: string[]
}

/** 系统「另存为」。`defaultPath` 可以只是文件名。用户取消时为 null。 */
export function pickSavePath(options: {
  title?: string
  defaultPath?: string
  filters?: FileFilter[]
}): Promise<string | null> {
  return saveDialog(options)
}

/** 系统「打开」，单选一个文件。用户取消时为 null。 */
export function pickOpenPath(options: {
  title?: string
  filters?: FileFilter[]
}): Promise<string | null> {
  return openDialog({ ...options, multiple: false, directory: false })
}

export function getTempPath(): Promise<string> {
  return call('native_get_temp_path')
}

export function getFonts(): Promise<string[]> {
  return call('native_get_fonts')
}

/** `message` 换成按 `status` 与 `failure` 出的说明（`notices.ts`）。 */
export async function checkUpdate(options: UpdateCheckOptions): Promise<UpdateCheckResult> {
  return localizeUpdateCheck(await call<UpdateCheckResult>('native_check_update', { options }))
}

export function readProtoFiles(paths: string[]): Promise<ProtoFile[]> {
  return call('native_read_proto_files', { paths })
}

/** Windows 上 .bat / .cmd 会被后端拒绝，这是刻意的，不要在前端绕过。 */
export function runFormatter(options: FormatterRunOptions): Promise<FormatterRunResult> {
  return call('native_run_formatter', { options })
}

/* ── 编解码 ───────────────────────────────────────────── */

export function codecDecode(options: CodecDecodeOptions): Promise<CodecDecodeResult> {
  return call('native_codec_decode', { options })
}

export function codecEncode(options: CodecEncodeOptions): Promise<CodecEncodeResult> {
  return call('native_codec_encode', { options })
}

export function codecDetect(options: CodecDetectOptions): Promise<CodecDetectResult> {
  return call('native_codec_detect', { options })
}

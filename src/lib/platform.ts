/**
 * 运行平台。
 *
 * 按 `navigator.userAgent` 同步判定：快捷键在启动时同步注册，等不了一次 IPC 往返。
 * 不引入 `@tauri-apps/plugin-os`：为一个布尔值多一个插件、多一条许可登记，不值。
 *
 * 要按平台测的函数把它当默认参数收进来（如 `lib/shortcuts.ts`），测试显式传值，不改这里。
 */
export const isMac = typeof navigator !== 'undefined' && /Macintosh|Mac OS X/.test(navigator.userAgent)

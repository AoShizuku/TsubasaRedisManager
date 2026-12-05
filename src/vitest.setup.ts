/*
 * 测试环境固定 zh-CN：现有断言是照中文原文写的（doc/frontend/i18n.md「测试」）。
 * Node 自带的 navigator.language 跟随系统，英文系统上设置 store 一建就会切到英文。
 */
if (typeof navigator !== 'undefined') {
  Object.defineProperty(navigator, 'language', { value: 'zh-CN', configurable: true })
}

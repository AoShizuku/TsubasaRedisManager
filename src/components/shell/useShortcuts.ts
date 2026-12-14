import { onBeforeUnmount, onMounted } from 'vue'
import { t } from '@/i18n'
import { isMac } from '@/lib/platform'
import { matchShortcut } from '@/lib/shortcuts'
import { useSessionsStore } from '@/stores/sessions'
import { useTabsStore } from '@/stores/tabs'
import { useUiStore } from '@/stores/ui'

/** 快捷键要做的事。返回 `false` 表示这次没做成，按键的默认行为不拦。 */
export interface ShortcutActions {
  /** 在新标签页作用域上开一个；一个会话都没开时提示后返回 `false`。 */
  openTab(kind: 'browser' | 'cli'): boolean
  closeActiveTab(): void
  /** 没有活动会话时返回 `false`。 */
  refresh(): boolean
}

/** 焦点在输入框里时不抢键：用户可能正在敲 Redis 命令。 */
function isTyping(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null
  if (!element) return false
  const tag = element.tagName
  return tag === 'INPUT' || tag === 'TEXTAREA' || element.isContentEditable
}

/** 按 `lib/shortcuts.ts` 的快捷键表分派按键。和 store 拆开是为了能按平台单测。 */
export function createShortcutHandler(actions: ShortcutActions, mac: boolean = isMac) {
  return function onKeydown(event: KeyboardEvent) {
    switch (matchShortcut(event, mac)) {
      case 'newKeyBrowser':
        if (isTyping(event.target)) return
        if (actions.openTab('browser')) event.preventDefault()
        return
      case 'newCli':
        if (actions.openTab('cli')) event.preventDefault()
        return
      case 'closeTab':
        /*
         * 先拦下来再判要不要关：webview 对 Ctrl+W 的默认行为是关掉整个窗口，
         * 漏出去比误关一个标签页严重得多（没有活动标签页时也一样要拦）。
         *
         * 输入框里让位：Ctrl+W 是 readline 的「删除前一个词」，用户想删个词
         * 却把标签页连内容一起弄没了。CLI 输入框自己接管了这个键并
         * stopPropagation，压根到不了这里；其余输入框拦住不做事就够了。
         * macOS 上的 ⌘W 走不到这里（`matchShortcut` 不认），由原生菜单处理。
         */
        event.preventDefault()
        if (isTyping(event.target)) return
        actions.closeActiveTab()
        return
      case 'refresh':
        if (actions.refresh()) event.preventDefault()
        return
      case 'commandPalette': // 占位，还没有动作
      case null:
        return
    }
  }
}

export function useShortcuts() {
  const sessions = useSessionsStore()
  const tabs = useTabsStore()
  const ui = useUiStore()

  const onKeydown = createShortcutHandler({
    openTab(kind) {
      const sessionId = sessions.selected?.sessionId ?? sessions.activeSessionId ?? null
      if (!sessionId) {
        ui.notify('warn', t.shell.openDbFirst)
        return false
      }
      tabs.open({ kind, sessionId })
      return true
    },
    closeActiveTab() {
      if (tabs.activeId) tabs.close(tabs.activeId)
    },
    refresh() {
      const sessionId = sessions.activeSessionId
      if (!sessionId) return false
      void sessions.rescan(sessionId)
      return true
    },
  })

  onMounted(() => window.addEventListener('keydown', onKeydown))
  onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
}

import { beforeEach, describe, expect, it, vi, type Mock } from 'vitest'
import { createShortcutHandler, type ShortcutActions } from './useShortcuts'

/* 只测分派：动作由测试注入，store 用不上 */
vi.mock('@/stores/sessions', () => ({ useSessionsStore: vi.fn() }))
vi.mock('@/stores/tabs', () => ({ useTabsStore: vi.fn() }))
vi.mock('@/stores/ui', () => ({ useUiStore: vi.fn() }))

const WIN = false
const MAC = true

const INPUT = { tagName: 'INPUT', isContentEditable: false }
const BODY = { tagName: 'BODY', isContentEditable: false }

function press(
  key: string,
  mods: { ctrl?: boolean; meta?: boolean; shift?: boolean } = {},
  target: object = BODY,
) {
  return {
    key,
    ctrlKey: !!mods.ctrl,
    metaKey: !!mods.meta,
    shiftKey: !!mods.shift,
    altKey: false,
    target,
    preventDefault: vi.fn(),
  }
}

type Press = ReturnType<typeof press>

let actions: { [K in keyof ShortcutActions]: Mock<ShortcutActions[K]> }

function fire(mac: boolean, event: Press) {
  createShortcutHandler(actions, mac)(event as unknown as KeyboardEvent)
  return event
}

describe('快捷键分派', () => {
  beforeEach(() => {
    actions = {
      openTab: vi.fn<ShortcutActions['openTab']>(() => true),
      closeActiveTab: vi.fn<ShortcutActions['closeActiveTab']>(),
      refresh: vi.fn<ShortcutActions['refresh']>(() => true),
    }
  })

  it('Windows：Ctrl W 关闭当前标签页', () => {
    const event = fire(WIN, press('w', { ctrl: true }))
    expect(event.preventDefault).toHaveBeenCalled()
    expect(actions.closeActiveTab).toHaveBeenCalledOnce()
  })

  it('Windows：输入框里的 Ctrl W 拦下默认行为但不关标签页', () => {
    const event = fire(WIN, press('w', { ctrl: true }, INPUT))
    expect(event.preventDefault).toHaveBeenCalled()
    expect(actions.closeActiveTab).not.toHaveBeenCalled()
  })

  it('macOS：keydown 不处理 ⌘W，默认行为也不拦', () => {
    for (const target of [BODY, INPUT]) {
      const event = fire(MAC, press('w', { meta: true }, target))
      expect(event.preventDefault).not.toHaveBeenCalled()
    }
    expect(actions.closeActiveTab).not.toHaveBeenCalled()
  })

  /*
   * CLI 输入框自己接 Ctrl W 删词并 stopPropagation（CliTab.vue 的 deleteWordBack），
   * 这一层挂在 window 的冒泡阶段，本来就收不到。即使收到了也不能关标签页；
   * macOS 上连默认行为都不碰。
   */
  it('CLI 的 Ctrl W：两个平台上快捷键层都不会关标签页', () => {
    fire(WIN, press('w', { ctrl: true }, INPUT))
    const mac = fire(MAC, press('w', { ctrl: true }, INPUT))
    expect(mac.preventDefault).not.toHaveBeenCalled()
    expect(actions.closeActiveTab).not.toHaveBeenCalled()
  })

  it('macOS：⌘B 新建 Key 浏览器，输入框里不抢键', () => {
    const event = fire(MAC, press('b', { meta: true }))
    expect(event.preventDefault).toHaveBeenCalled()
    expect(actions.openTab).toHaveBeenCalledWith('browser')

    actions.openTab.mockClear()
    const typing = fire(MAC, press('b', { meta: true }, INPUT))
    expect(typing.preventDefault).not.toHaveBeenCalled()
    expect(actions.openTab).not.toHaveBeenCalled()
  })

  it('Ctrl ` 在输入框里照常新建命令行，两个平台一样', () => {
    for (const mac of [WIN, MAC]) {
      actions.openTab.mockClear()
      const event = fire(mac, press('`', { ctrl: true }, INPUT))
      expect(event.preventDefault).toHaveBeenCalled()
      expect(actions.openTab).toHaveBeenCalledWith('cli')
    }
  })

  it('没有作用域会话时不拦默认行为', () => {
    actions.openTab.mockReturnValue(false)
    const event = fire(WIN, press('b', { ctrl: true }))
    expect(actions.openTab).toHaveBeenCalledWith('browser')
    expect(event.preventDefault).not.toHaveBeenCalled()
  })

  it('macOS：⌘R 与 F5 都刷新', () => {
    expect(fire(MAC, press('r', { meta: true })).preventDefault).toHaveBeenCalled()
    expect(fire(MAC, press('F5')).preventDefault).toHaveBeenCalled()
    expect(actions.refresh).toHaveBeenCalledTimes(2)
  })

  it('没有活动会话时 F5 不拦默认行为', () => {
    actions.refresh.mockReturnValue(false)
    const event = fire(WIN, press('F5'))
    expect(actions.refresh).toHaveBeenCalledOnce()
    expect(event.preventDefault).not.toHaveBeenCalled()
  })

  it('命令面板只是占位，按了什么也不做', () => {
    const event = fire(WIN, press('P', { ctrl: true, shift: true }))
    expect(event.preventDefault).not.toHaveBeenCalled()
    expect(actions.openTab).not.toHaveBeenCalled()
  })
})

import { describe, expect, it } from 'vitest'
import {
  chordCaps,
  LISTED_SHORTCUTS,
  matchShortcut,
  shortcutCaps,
  shortcutLabel,
  shortcutNote,
  type KeyInput,
} from './shortcuts'

const WIN = false
const MAC = true

function press(key: string, mods: { ctrl?: boolean; meta?: boolean; shift?: boolean; alt?: boolean } = {}): KeyInput {
  return { key, ctrlKey: !!mods.ctrl, metaKey: !!mods.meta, shiftKey: !!mods.shift, altKey: !!mods.alt }
}

describe('快捷键文案', () => {
  it('Windows / Linux 保持原来的写法', () => {
    expect(shortcutLabel('newKeyBrowser', WIN)).toBe('Ctrl B')
    expect(shortcutLabel('newCli', WIN)).toBe('Ctrl `')
    expect(shortcutLabel('closeTab', WIN)).toBe('Ctrl W')
    expect(shortcutLabel('commandPalette', WIN)).toBe('Ctrl ⇧ P')
    expect(shortcutLabel('refresh', WIN)).toBe('F5')
  })

  it('macOS 用符号、不加空格；新建命令行仍是 Ctrl', () => {
    expect(shortcutLabel('newKeyBrowser', MAC)).toBe('⌘B')
    expect(shortcutLabel('newCli', MAC)).toBe('⌃`')
    expect(shortcutLabel('closeTab', MAC)).toBe('⌘W')
    expect(shortcutLabel('commandPalette', MAC)).toBe('⇧⌘P')
    expect(shortcutLabel('refresh', MAC)).toBe('⌘R')
  })

  it('macOS 的修饰键按 Apple 的惯例 ⌃ ⇧ ⌘ 排列，与原生菜单一致', () => {
    expect(chordCaps({ key: 'k', mods: ['primary', 'shift', 'ctrl'] }, MAC)).toEqual(['⌃⇧⌘K'])
    expect(chordCaps({ key: 'k', mods: ['shift', 'primary'] }, WIN)).toEqual(['Ctrl', '⇧', 'K'])
  })

  it('设置页在 Windows / Linux 上与原来的表格逐行一致', () => {
    const rows = LISTED_SHORTCUTS.map((id) => [id, shortcutCaps(id, WIN), shortcutNote(id, WIN)])
    expect(rows).toEqual([
      ['newKeyBrowser', ['Ctrl', 'B'], null],
      ['newCli', ['Ctrl', '`'], null],
      ['closeTab', ['Ctrl', 'W'], 'notInInputs'],
      ['refresh', ['F5'], null],
      ['treeNavigation', ['↑', '↓', '←', '→'], null],
      ['cliHistory', ['↑', '↓'], 'inCli'],
      ['deleteWord', ['Ctrl', 'W'], 'inCli'],
      ['clearScreen', ['Ctrl', 'L'], 'inCli'],
    ])
  })

  it('设置页在 macOS 上：⌘W 没有「输入框内不生效」，刷新列出 ⌘R 与 F5，CLI 的键是 ⌃', () => {
    const rows = LISTED_SHORTCUTS.map((id) => [id, shortcutCaps(id, MAC), shortcutNote(id, MAC)])
    expect(rows).toEqual([
      ['newKeyBrowser', ['⌘B'], null],
      ['newCli', ['⌃`'], null],
      ['closeTab', ['⌘W'], null],
      ['refresh', ['⌘R', 'F5'], null],
      ['treeNavigation', ['↑', '↓', '←', '→'], null],
      ['cliHistory', ['↑', '↓'], 'inCli'],
      ['deleteWord', ['⌃W'], 'inCli'],
      ['clearScreen', ['⌃L'], 'inCli'],
    ])
  })

  it('命令面板是占位，设置页不列', () => {
    expect(LISTED_SHORTCUTS).not.toContain('commandPalette')
  })
})

describe('快捷键匹配：Windows / Linux', () => {
  it('应用命令用 Ctrl', () => {
    expect(matchShortcut(press('b', { ctrl: true }), WIN)).toBe('newKeyBrowser')
    expect(matchShortcut(press('`', { ctrl: true }), WIN)).toBe('newCli')
    expect(matchShortcut(press('w', { ctrl: true }), WIN)).toBe('closeTab')
    expect(matchShortcut(press('P', { ctrl: true, shift: true }), WIN)).toBe('commandPalette')
  })

  it('大写锁定下照样认', () => {
    expect(matchShortcut(press('B', { ctrl: true }), WIN)).toBe('newKeyBrowser')
  })

  it('修饰键要对得上：多按 Shift、AltGr（Ctrl + Alt）、⌘ 都不算', () => {
    expect(matchShortcut(press('B', { ctrl: true, shift: true }), WIN)).toBeNull()
    expect(matchShortcut(press('w', { ctrl: true, alt: true }), WIN)).toBeNull()
    expect(matchShortcut(press('b', { meta: true }), WIN)).toBeNull()
    expect(matchShortcut(press('b'), WIN)).toBeNull()
  })

  it('F5 不看修饰键；Ctrl R 不是刷新', () => {
    expect(matchShortcut(press('F5'), WIN)).toBe('refresh')
    expect(matchShortcut(press('F5', { shift: true }), WIN)).toBe('refresh')
    expect(matchShortcut(press('F5', { ctrl: true }), WIN)).toBe('refresh')
    expect(matchShortcut(press('r', { ctrl: true }), WIN)).toBeNull()
  })

  it('CLI 的 Ctrl L 不是全局快捷键', () => {
    expect(matchShortcut(press('l', { ctrl: true }), WIN)).toBeNull()
  })
})

describe('快捷键匹配：macOS', () => {
  it('应用命令用 ⌘，Ctrl 不算', () => {
    expect(matchShortcut(press('b', { meta: true }), MAC)).toBe('newKeyBrowser')
    expect(matchShortcut(press('p', { meta: true, shift: true }), MAC)).toBe('commandPalette')
    expect(matchShortcut(press('b', { ctrl: true }), MAC)).toBeNull()
  })

  it('新建命令行是 Ctrl `，⌘` 留给系统', () => {
    expect(matchShortcut(press('`', { ctrl: true }), MAC)).toBe('newCli')
    expect(matchShortcut(press('`', { meta: true }), MAC)).toBeNull()
  })

  it('⌘W 不认（交给原生菜单），Ctrl W 也不是关闭', () => {
    expect(matchShortcut(press('w', { meta: true }), MAC)).toBeNull()
    expect(matchShortcut(press('w', { ctrl: true }), MAC)).toBeNull()
  })

  it('刷新是 ⌘R，F5 保留', () => {
    expect(matchShortcut(press('r', { meta: true }), MAC)).toBe('refresh')
    expect(matchShortcut(press('F5'), MAC)).toBe('refresh')
    expect(matchShortcut(press('r', { ctrl: true }), MAC)).toBeNull()
  })
})

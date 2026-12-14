import { isMac } from './platform'

/**
 * 快捷键表：快捷键只登记这一处。规则见 doc/frontend/tabs.md「快捷键」。
 *
 * - `app` 是全局快捷键，`components/shell/useShortcuts.ts` 按这张表匹配按键；
 * - `tree` / `cli` 是组件自己接的局部键（树的方向键、CLI 借的 readline 键），这里登记的是它们的文案。
 *
 * 按键文案（设置 → 快捷键的表格、`TabBar.vue` 的菜单项、空闲页、标题栏的命令面板入口）一律从这里取。
 * 带平台差异的函数都收一个 `mac` 参数，默认是 `isMac`，测试显式传。
 */

/**
 * 修饰键。`primary` 是主修饰键：Windows / Linux 上是 Ctrl，macOS 上是 ⌘，应用命令用它。
 * `ctrl` 是字面的 Ctrl，两个平台一样：readline 键在 Mac 的终端里也是 Ctrl。
 */
export type Modifier = 'primary' | 'ctrl' | 'shift'

/**
 * 一个组合键。修饰键要与 `mods` 对得上，多按一个也不算；Alt 一律不能按着：
 * Windows 上 AltGr 就是 Ctrl + Alt，会撞上 Ctrl 组合。`anyMods` 的除外。
 */
export interface Chord {
  /** `KeyboardEvent.key` 的值，字母写小写；比较时不分大小写（按着 Shift 时是大写） */
  readonly key: string
  readonly mods?: readonly Modifier[]
  /**
   * 不看修饰键，只给 F5：带修饰键的 F5 在 WebView2 里是整页重新加载，前端状态全丢，
   * 不如都当成刷新当前视图。
   */
  readonly anyMods?: boolean
}

export type ShortcutScope = 'app' | 'tree' | 'cli'

/** 设置页上紧跟在按键后面的限定，文案是 `t.settings.shortcuts` 里的同名条目。 */
export type ShortcutNote = 'notInInputs' | 'inCli'

interface ShortcutDef {
  readonly scope: ShortcutScope
  readonly keys: readonly Chord[]
  readonly note?: ShortcutNote
  /** macOS 上与上面不同的部分 */
  readonly mac?: {
    readonly keys?: readonly Chord[]
    /** `null`：macOS 上没有限定 */
    readonly note?: ShortcutNote | null
    /** macOS 上前端 keydown 不处理，交给原生菜单 */
    readonly menu?: boolean
  }
  /** 占位：只有入口文案、还没有动作，设置页不列 */
  readonly placeholder?: boolean
}

const F5: Chord = { key: 'F5', anyMods: true }
const UP: Chord = { key: 'ArrowUp' }
const DOWN: Chord = { key: 'ArrowDown' }

/** 设置页列出的条目，键名就是文案键（`t.settings.shortcuts[id]`），顺序就是表格的行序。 */
export const SHORTCUTS = {
  newKeyBrowser: { scope: 'app', keys: [{ key: 'b', mods: ['primary'] }] },
  /** `` ⌘` `` 是 macOS「同一应用的窗口间切换」，不能占，所以两个平台都是 Ctrl。 */
  newCli: { scope: 'app', keys: [{ key: '`', mods: ['ctrl'] }] },
  /**
   * macOS 上 ⌘W 交给原生菜单：菜单与 keydown 谁先拿到这个键没法保证，只让一方处理，
   * 不管谁先都只关一个标签页。⌘W 不是文本编辑键，输入框里也关，所以没有限定。
   */
  closeTab: {
    scope: 'app',
    keys: [{ key: 'w', mods: ['primary'] }],
    note: 'notInInputs',
    mac: { note: null, menu: true },
  },
  refresh: {
    scope: 'app',
    keys: [F5],
    // Mac 键盘的 F 键默认是媒体键
    mac: { keys: [{ key: 'r', mods: ['primary'] }, F5] },
  },
  treeNavigation: { scope: 'tree', keys: [UP, DOWN, { key: 'ArrowLeft' }, { key: 'ArrowRight' }] },
  cliHistory: { scope: 'cli', keys: [UP, DOWN], note: 'inCli' },
  deleteWord: { scope: 'cli', keys: [{ key: 'w', mods: ['ctrl'] }], note: 'inCli' },
  clearScreen: { scope: 'cli', keys: [{ key: 'l', mods: ['ctrl'] }], note: 'inCli' },
  /** 命令面板还没做，标题栏只占住入口与按键。 */
  commandPalette: { scope: 'app', keys: [{ key: 'p', mods: ['primary', 'shift'] }], placeholder: true },
} as const satisfies Record<string, ShortcutDef>

export type ShortcutId = keyof typeof SHORTCUTS

/** 全局快捷键，`matchShortcut` 只会返回这些。 */
export type AppShortcutId = {
  [K in ShortcutId]: (typeof SHORTCUTS)[K]['scope'] extends 'app' ? K : never
}[ShortcutId]

/** 设置页列出的快捷键。 */
export type ListedShortcutId = {
  [K in ShortcutId]: (typeof SHORTCUTS)[K] extends { placeholder: true } ? never : K
}[ShortcutId]

const DEFS: Readonly<Record<ShortcutId, ShortcutDef>> = SHORTCUTS
const IDS = Object.keys(SHORTCUTS) as ShortcutId[]
const APP_IDS = IDS.filter((id): id is AppShortcutId => DEFS[id].scope === 'app')

export const LISTED_SHORTCUTS: readonly ListedShortcutId[] = IDS.filter(
  (id): id is ListedShortcutId => !DEFS[id].placeholder,
)

/** 这个平台上的各个备选组合。 */
export function shortcutChords(id: ShortcutId, mac: boolean = isMac): readonly Chord[] {
  const def = DEFS[id]
  return (mac && def.mac?.keys) || def.keys
}

export type KeyInput = Pick<KeyboardEvent, 'key' | 'ctrlKey' | 'metaKey' | 'shiftKey' | 'altKey'>

function chordMatches(chord: Chord, event: KeyInput, mac: boolean): boolean {
  if (event.key.toLowerCase() !== chord.key.toLowerCase()) return false
  if (chord.anyMods) return true
  const mods = chord.mods ?? []
  const primary = mods.includes('primary')
  return (
    event.ctrlKey === (mods.includes('ctrl') || (primary && !mac)) &&
    event.metaKey === (primary && mac) &&
    event.shiftKey === mods.includes('shift') &&
    !event.altKey
  )
}

/** 按下的键对应哪个全局快捷键。macOS 上交给原生菜单的那些不认。 */
export function matchShortcut(event: KeyInput, mac: boolean = isMac): AppShortcutId | null {
  for (const id of APP_IDS) {
    if (mac && DEFS[id].mac?.menu) continue
    if (shortcutChords(id, mac).some((chord) => chordMatches(chord, event, mac))) return id
  }
  return null
}

/* ── 文案 ─────────────────────────────────────────────── */

/**
 * 修饰键的先后。Windows / Linux 沿用 `Ctrl ⇧ P`；macOS 按 Apple 的惯例 ⌃ ⌥ ⇧ ⌘，
 * 与原生菜单上显示的一致（`⇧⌘P`）。
 */
const MOD_ORDER = {
  other: ['ctrl', 'primary', 'shift'],
  mac: ['ctrl', 'shift', 'primary'],
} as const satisfies Record<string, readonly Modifier[]>

const MOD_CAPS = {
  /** 沿用 `Ctrl ⇧ P` 的写法：Ctrl 写字，Shift 用符号 */
  other: { primary: 'Ctrl', ctrl: 'Ctrl', shift: '⇧' },
  mac: { primary: '⌘', ctrl: '⌃', shift: '⇧' },
} as const satisfies Record<string, Record<Modifier, string>>

const KEY_CAPS: Readonly<Record<string, string>> = {
  ArrowUp: '↑',
  ArrowDown: '↓',
  ArrowLeft: '←',
  ArrowRight: '→',
}

function keyCap(key: string): string {
  return KEY_CAPS[key] ?? (key.length === 1 ? key.toUpperCase() : key)
}

/**
 * 一个组合的键帽。Windows / Linux 每个键一个（`Ctrl` `⇧` `P`）；
 * macOS 用符号、整个组合一个、不加空格（`⇧⌘P`）。
 */
export function chordCaps(chord: Chord, mac: boolean = isMac): string[] {
  const platform = mac ? 'mac' : 'other'
  const names = MOD_CAPS[platform]
  const caps: string[] = MOD_ORDER[platform].filter((mod) => chord.mods?.includes(mod)).map((mod) => names[mod])
  caps.push(keyCap(chord.key))
  return mac ? [caps.join('')] : caps
}

/** 设置页的按键列：各个备选组合的键帽依次排开，如 macOS 的刷新是 `⌘R` `F5`。 */
export function shortcutCaps(id: ShortcutId, mac: boolean = isMac): string[] {
  return shortcutChords(id, mac).flatMap((chord) => chordCaps(chord, mac))
}

/** 菜单项、空闲页、标题栏上的一行文案：第一个组合，键帽之间空一格（`Ctrl ⇧ P` / `⇧⌘P`）。 */
export function shortcutLabel(id: ShortcutId, mac: boolean = isMac): string {
  return chordCaps(shortcutChords(id, mac)[0], mac).join(' ')
}

/** 设置页上按键后面的限定。 */
export function shortcutNote(id: ShortcutId, mac: boolean = isMac): ShortcutNote | null {
  const def = DEFS[id]
  if (mac && def.mac?.note !== undefined) return def.mac.note
  return def.note ?? null
}

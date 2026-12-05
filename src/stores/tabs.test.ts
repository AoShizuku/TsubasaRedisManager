import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { setLocale } from '@/i18n'
import { textKeyId } from '@/lib/redisKey'
import { useTabsStore } from './tabs'

/*
 * 标签页的标题不存进 Tab：类型词与作用域都在渲染时取，已开的标签页切换语言后标题随之变化。
 * 会话 store 只用到会话表与作用域两个字段，给一个普通对象就够了。
 */
const sessions = vi.hoisted(() => ({
  sessions: new Map<string, { id: string; name: string; db: number; cluster: boolean; connectionKey: string }>(),
  activeSessionId: null as string | null,
  selected: null,
}))
vi.mock('./sessions', () => ({ useSessionsStore: () => sessions }))

describe('标签页标题', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    sessions.sessions.clear()
    sessions.sessions.set('s1', { id: 's1', name: 'prod', db: 0, cluster: false, connectionKey: 'prod' })
  })
  afterEach(() => setLocale('zh-CN'))

  it('类型词与断开占位随语言切换变化', () => {
    const tabs = useTabsStore()
    const browser = tabs.open({ kind: 'browser', sessionId: 's1' })
    const memory = tabs.open({ kind: 'memory', sessionId: 'gone' })

    expect(tabs.kindLabel(browser)).toBe('Key 浏览器')
    expect(tabs.kindLabel(memory)).toBe('内存分析')
    expect(tabs.shortScope('gone')).toBe('已断开')
    expect(tabs.scopeLabel('s1')).toBe('prod / db0')

    setLocale('en')
    expect(tabs.kindLabel(browser)).toBe('Key browser')
    expect(tabs.kindLabel(memory)).toBe('Memory analysis')
    expect(tabs.shortScope('gone')).toBe('Disconnected')
    expect(tabs.scopeLabel('s1')).toBe('prod / db0')
  })

  it('key 标签页没有类型词', () => {
    const tabs = useTabsStore()
    const tab = tabs.open({ kind: 'key', sessionId: 's1', key: textKeyId('user:1') })
    expect(tabs.kindLabel(tab)).toBe('')
  })
})

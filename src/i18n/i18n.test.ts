import { computed } from 'vue'
import { afterEach, describe, expect, it } from 'vitest'
import en from './en'
import zh from './zh'
import { languageOptions, locale, resolveLocale, setLocale, t } from '.'

const HAN = /[\u3400-\u9fff\uf900-\ufaff\u3000-\u303f\uff01-\uff5e]/

/**
 * 什么形状都能冒充的样例参数：当数字是 2、当字符串是 "2"，取任何属性、调用、迭代都还是它自己。
 * 词典函数的参数可能是数字、字符串、对象或数组，逐个手写样例跟不上条目的增长。
 */
const anything: unknown = new Proxy(function () {}, {
  get(_target, key) {
    if (key === Symbol.toPrimitive) return () => 2
    if (key === 'length') return 2
    if (key === Symbol.iterator) return function* () {
      yield anything
      yield anything
    }
    return anything
  },
  apply: () => anything,
})

const SAMPLES: unknown[] = [0, 1, 2, 'sample', true, false, anything]

type Leaf = { path: string; value: unknown }

function leaves(node: unknown, path: string, out: Leaf[] = []): Leaf[] {
  if (node !== null && typeof node === 'object') {
    for (const [key, child] of Object.entries(node)) leaves(child, path ? `${path}.${key}` : key, out)
  } else {
    out.push({ path, value: node })
  }
  return out
}

/** 每个函数条目按样例逐个求值，抛异常的样例跳过；一个都求不出来算失败。 */
function evaluate(fn: (...args: unknown[]) => unknown): unknown[] {
  const results: unknown[] = []
  for (const sample of SAMPLES) {
    try {
      results.push(fn(...Array.from({ length: Math.max(fn.length, 4) }, () => sample)))
    } catch {
      // 样例不合这个函数的胃口，换下一个
    }
  }
  return results
}

describe('词典', () => {
  it('中英两份词典的条目一一对应', () => {
    const zhLeaves = leaves(zh, '')
    const enLeaves = leaves(en, '')
    expect(enLeaves.map((leaf) => leaf.path)).toEqual(zhLeaves.map((leaf) => leaf.path))
    for (const [index, leaf] of zhLeaves.entries()) {
      expect(typeof enLeaves[index].value, leaf.path).toBe(typeof leaf.value)
    }
  })

  it('英文词典里没有中文：静态文案与函数对样例参数求值的结果都查', () => {
    for (const { path, value } of leaves(en, '')) {
      if (typeof value === 'string') {
        expect(HAN.test(value), `${path}: ${value}`).toBe(false)
        continue
      }
      expect(typeof value, path).toBe('function')
      const results = evaluate(value as (...args: unknown[]) => unknown)
      expect(results.length, `${path}：没有一个样例参数能求值`).toBeGreaterThan(0)
      for (const result of results) {
        expect(typeof result, path).toBe('string')
        expect(HAN.test(result as string), `${path}: ${String(result)}`).toBe(false)
      }
    }
  })
})

describe('语言切换', () => {
  afterEach(() => setLocale('zh-CN'))

  it('不经设置 store 时是中文', () => {
    expect(locale.value).toBe('zh-CN')
    expect(t.common.cancel).toBe('取消')
  })

  it('切换语言后 computed 里的文案随之变化', () => {
    const label = computed(() => t.common.cancel)
    expect(label.value).toBe('取消')
    setLocale('en')
    expect(label.value).toBe('Cancel')
    expect(locale.value).toBe('en')
  })

  it('auto 按系统语言判定：zh 开头取简体中文，其余英文', () => {
    expect(resolveLocale('auto', 'zh-CN')).toBe('zh-CN')
    expect(resolveLocale('auto', 'zh-TW')).toBe('zh-CN')
    expect(resolveLocale('auto', 'ZH')).toBe('zh-CN')
    expect(resolveLocale('auto', 'en-US')).toBe('en')
    expect(resolveLocale('auto', 'ja-JP')).toBe('en')
    expect(resolveLocale('auto', undefined)).toBe('en')
  })

  it('显式设置优先于系统语言；存坏了的值按 auto 处理', () => {
    expect(resolveLocale('en', 'zh-CN')).toBe('en')
    expect(resolveLocale('zh-CN', 'en-US')).toBe('zh-CN')
    expect(resolveLocale('fr' as never, 'zh-CN')).toBe('zh-CN')
  })

  it('语言选项：语言名用各自的文字写、不随界面变，跟随系统注明此刻判定出的语言', () => {
    expect(languageOptions('en-US')).toEqual([
      { value: 'auto', label: '跟随系统（English）' },
      { value: 'zh-CN', label: '简体中文' },
      { value: 'en', label: 'English' },
    ])
    setLocale('en')
    expect(languageOptions('zh-TW')).toEqual([
      { value: 'auto', label: 'Follow system (简体中文)' },
      { value: 'zh-CN', label: '简体中文' },
      { value: 'en', label: 'English' },
    ])
  })
})

import { computed, ref } from 'vue'
import type { Messages } from './types'
import zh from './zh'
import en from './en'

export type { Messages } from './types'

/** 界面语言。只有这两种，见 doc/frontend/i18n.md。 */
export type Locale = 'zh-CN' | 'en'

/** 设置里的语言选项：`auto` 按系统语言判定。 */
export type LanguageSetting = 'auto' | Locale

/**
 * 各语言的名字，一律用该语言自己的文字写，不随界面语言变：看不懂当前界面的人也要能认出自己的语言。
 * 所以它们是数据而不是文案，不进词典 —— 英文词典里不许出现中文（i18n.test.ts）。
 */
export const LOCALE_NAMES: Readonly<Record<Locale, string>> = {
  'zh-CN': '简体中文',
  en: 'English',
}

const DICTIONARIES: Record<Locale, Messages> = { 'zh-CN': zh, en }

/* 起始值是 zh-CN：设置 store 建立时（`applyToDocument`）才按用户设置改写。
   不建设置 store 的单元测试因此一直是中文。 */
const current = ref<Locale>('zh-CN')

/** 当前界面语言，只读。改语言走设置 store 的 `language`，不要直接调 `setLocale`。 */
export const locale = computed(() => current.value)

/** 只给设置 store 用。 */
export function setLocale(next: Locale) {
  current.value = next
}

/**
 * `auto` 按系统语言判定：`zh` 开头取简体中文，其余一律英文。
 * 繁体（zh-TW / zh-HK）也落到简体：只有两种语言，简体比英文更近。
 */
export function resolveLocale(setting: LanguageSetting, systemLanguage: string | undefined): Locale {
  // localStorage 里存坏了的值按 auto 处理，而不是拿去查一本不存在的词典
  if (setting === 'zh-CN' || setting === 'en') return setting
  return systemLanguage?.toLowerCase().startsWith('zh') ? 'zh-CN' : 'en'
}

/**
 * 取文案的唯一入口：`t.命名空间.条目`，带参数的条目是函数。
 *
 * 每次访问 `t.xxx` 都读一次 `locale`，所以在模板、`computed`、`watch` 里取的文案随切换重新求值；
 * 存进普通变量的不会。**不要在模块顶层或 setup 的普通 const 里取文案**，见
 * doc/frontend/i18n.md「文案必须在渲染时取」。
 */
export const t: Messages = new Proxy({} as Messages, {
  get(_target, namespace) {
    return (DICTIONARIES[current.value] as unknown as Record<PropertyKey, unknown>)[namespace]
  },
})

/**
 * 设置里的语言选项。`auto` 注明此刻判定成了哪种语言：只写「跟随系统」，用户不知道系统被认成了什么。
 * 选项的文案在调用时取，放进 `computed` 才会随切换变。
 */
export function languageOptions(systemLanguage: string | undefined): Array<{ value: LanguageSetting; label: string }> {
  return [
    { value: 'auto', label: t.settings.appearance.language.auto(LOCALE_NAMES[resolveLocale('auto', systemLanguage)]) },
    { value: 'zh-CN', label: LOCALE_NAMES['zh-CN'] },
    { value: 'en', label: LOCALE_NAMES.en },
  ]
}

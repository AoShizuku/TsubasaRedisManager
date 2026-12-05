import { afterEach, describe, expect, it } from 'vitest'
import { setLocale } from '@/i18n'
import {
  formatApproxPercent,
  formatCount,
  formatDuration,
  formatRelativeTime,
  formatSpan,
  formatTtl,
} from './format'

/* 中文是既有输出，钉住不变；英文是读数与句子两种形态，位宽要稳定的那几个尤其要钉。 */

const NOW = 1_700_000_000_000
const ago = (seconds: number) => NOW - seconds * 1000

describe('中文输出', () => {
  it('formatTtl：状态词与超过一天的天数前缀', () => {
    expect(formatTtl(-1)).toBe('不过期')
    expect(formatTtl(-2)).toBe('已删除')
    expect(formatTtl(0)).toBe('已过期')
    expect(formatTtl(59)).toBe('00:00:59')
    expect(formatTtl(3 * 86_400 + 3_661)).toBe('3天 01:01:01')
  })

  it('formatApproxPercent：必须带「约」，floor 且封顶 99', () => {
    expect(formatApproxPercent(0.425)).toBe('约 42%')
    expect(formatApproxPercent(1)).toBe('约 99%')
  })

  it('formatSpan 与 formatRelativeTime', () => {
    expect(formatSpan(45)).toBe('45 秒')
    expect(formatSpan(3 * 86_400)).toBe('3 天')
    expect(formatRelativeTime(ago(30), NOW)).toBe('刚刚')
    expect(formatRelativeTime(ago(5 * 60), NOW)).toBe('5 分钟前')
  })
})

describe('英文输出', () => {
  afterEach(() => setLocale('zh-CN'))

  it('formatTtl：天数写成 `Nd`，时钟部分不变', () => {
    setLocale('en')
    expect(formatTtl(-1)).toBe('No expiry')
    expect(formatTtl(-2)).toBe('Deleted')
    expect(formatTtl(0)).toBe('Expired')
    expect(formatTtl(59)).toBe('00:00:59')
    expect(formatTtl(3 * 86_400 + 3_661)).toBe('3d 01:01:01')
    expect(formatTtl(12 * 86_400)).toBe('12d 00:00:00')
  })

  it('formatApproxPercent：近似标记是 `~`，同样封顶 99', () => {
    setLocale('en')
    expect(formatApproxPercent(0)).toBe('~0%')
    expect(formatApproxPercent(0.425)).toBe('~42%')
    expect(formatApproxPercent(1)).toBe('~99%')
  })

  it('formatDuration：紧凑单位，第二级补零', () => {
    setLocale('en')
    expect(formatDuration(999)).toBe('999 ms')
    expect(formatDuration(59_999)).toBe('59 s')
    expect(formatDuration(18 * 60_000 + 9_500)).toBe('18 min 09 s')
    expect(formatDuration(3_600_000 + 5 * 60_000)).toBe('1 h 05 min')
    expect(formatDuration(3 * 86_400_000 + 4 * 3_600_000)).toBe('3 d 04 h')
    expect(formatDuration(Number.NaN)).toBe('—')
  })

  it('formatSpan：放进句子里念，单位拼全并分单复数', () => {
    setLocale('en')
    expect(formatSpan(1)).toBe('1 second')
    expect(formatSpan(45)).toBe('45 seconds')
    expect(formatSpan(60)).toBe('1 minute')
    expect(formatSpan(2 * 3600)).toBe('2 hours')
    expect(formatSpan(86_400)).toBe('1 day')
    expect(formatSpan(1500 * 86_400)).toBe('1,500 days')
  })

  it('formatRelativeTime', () => {
    setLocale('en')
    expect(formatRelativeTime(ago(30), NOW)).toBe('just now')
    expect(formatRelativeTime(ago(5 * 60), NOW)).toBe('5 min ago')
    expect(formatRelativeTime(ago(3 * 3600), NOW)).toBe('3 h ago')
    expect(formatRelativeTime(ago(2 * 86_400), NOW)).toBe('2 d ago')
  })

  it('formatCount 两种语言都是 en-US 千分位', () => {
    expect(formatCount(1_234_567)).toBe('1,234,567')
    setLocale('en')
    expect(formatCount(1_234_567)).toBe('1,234,567')
  })
})

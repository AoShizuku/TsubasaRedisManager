/** `lib/format.ts` 的时间、时长、近似进度；`lib/redisText.ts` 的编辑拦截理由。 */
export default {
  /** 「约」是契约不是措辞，见 doc/frontend/key-tree.md「诚实信号」。 */
  approxPercent: (percent: number) => `约 ${percent}%`,
  /** TTL 倒计时读数。不过期 / 已删除用 `common` 的。 */
  ttl: {
    expired: '已过期',
    /** 超过一天前置天数；`clock` 是 `HH:MM:SS`。 */
    withDays: (days: number, clock: string) => `${days}天 ${clock}`,
  },
  /** `formatSpan`：塞进句子里念的时间跨度，一个单位。 */
  span: {
    seconds: (n: number) => `${n} 秒`,
    minutes: (n: number) => `${n} 分钟`,
    hours: (n: number) => `${n} 小时`,
    days: (n: number) => `${n} 天`,
  },
  /** `formatDuration`：表格读数，两级单位，第二级已补零。 */
  duration: {
    ms: (n: number) => `${n} 毫秒`,
    seconds: (n: number) => `${n} 秒`,
    minutes: (minutes: number, seconds: string) => `${minutes} 分 ${seconds} 秒`,
    hours: (hours: number, minutes: string) => `${hours} 小时 ${minutes} 分`,
    days: (days: number, hours: string) => `${days} 天 ${hours} 小时`,
  },
  /** `formatRelativeTime`。 */
  relative: {
    justNow: '刚刚',
    minutes: (n: number) => `${n} 分钟前`,
    hours: (n: number) => `${n} 小时前`,
    days: (n: number) => `${n} 天前`,
  },
  /** `lib/redisText.ts`：值不能放进文本编辑框、成员不能定位的原因。 */
  editBlocked: {
    truncated: '值被截断，保存会丢掉未显示的部分',
    binary: '值不是 UTF-8，编辑框里显示的是十六进制',
    memberTruncated: '成员被截断，拿不到完整字节就无法定位它，请走 CLI 标签页',
  },
} as const

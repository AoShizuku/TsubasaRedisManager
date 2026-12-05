import type { Messages } from '../types'
import { count, plural } from '../helpers'

const format: Messages['format'] = {
  approxPercent: (percent) => `~${percent}%`,
  ttl: {
    expired: 'Expired',
    withDays: (days, clock) => `${days}d ${clock}`,
  },
  span: {
    seconds: (n) => `${count(n)} ${plural(n, 'second', 'seconds')}`,
    minutes: (n) => `${count(n)} ${plural(n, 'minute', 'minutes')}`,
    hours: (n) => `${count(n)} ${plural(n, 'hour', 'hours')}`,
    days: (n) => `${count(n)} ${plural(n, 'day', 'days')}`,
  },
  duration: {
    ms: (n) => `${n} ms`,
    seconds: (n) => `${n} s`,
    minutes: (minutes, seconds) => `${minutes} min ${seconds} s`,
    hours: (hours, minutes) => `${hours} h ${minutes} min`,
    days: (days, hours) => `${days} d ${hours} h`,
  },
  relative: {
    justNow: 'just now',
    minutes: (n) => `${n} min ago`,
    hours: (n) => `${n} h ago`,
    days: (n) => `${n} d ago`,
  },
  editBlocked: {
    truncated: "The value is truncated; saving would drop the part that isn't shown",
    binary: "The value isn't UTF-8; the editor shows it as hex",
    memberTruncated: "The member is truncated and can't be located without its full bytes; use the CLI tab",
  },
}

export default format

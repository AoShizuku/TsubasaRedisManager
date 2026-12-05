import type { Messages } from '../types'
import { count, plural } from '../helpers'

const tools: Messages['tools'] = {
  clear: 'Clear',
  startFailed: 'Failed to start task',

  cli: {
    clear: 'Clear',
    empty: 'Type a Redis command and press Enter. ↑ / ↓ for history.',
    busy: 'The previous command is still running',
    readonlyBlocked: (command) => `Read-only mode: ${command} is a write command and was blocked`,
  },

  monitor: {
    running: 'MONITOR running',
    stopped: 'Stopped',
    pause: 'Pause',
    resume: 'Resume',
    restart: 'Restart',
    count: (n) => `${count(n)} ${plural(n, 'command', 'commands')}`,
    warning:
      'MONITOR makes the server stream every command it receives, which noticeably slows throughput on a production database. Stop it when you are done.',
    dropped: (dropped, kept) =>
      `Dropped the oldest ${count(dropped)} ${plural(dropped, 'command', 'commands')}; keeping only the latest ${count(kept)}`,
    columns: {
      time: 'Time',
      source: 'Source',
      command: 'Command',
    },
  },

  pubsub: {
    kind: {
      channel: 'Channel',
      pattern: 'Pattern',
    },
    subscribe: 'Subscribe',
    unsubscribe: 'Unsubscribe',
    count: (n) => `${count(n)} ${plural(n, 'message', 'messages')}`,
    empty:
      "Enter channels or patterns, then subscribe. While subscribed, this connection is tied up and can't run other commands.",
    needChannel: 'Enter a channel name',
    needPattern: 'Enter a pattern',
    columns: {
      channel: 'Channel',
      pattern: 'Pattern',
      message: 'Message',
    },
  },

  memory: {
    patternPlaceholder: 'MATCH pattern',
    minSize: 'Min',
    bytesLimit: 'bytes · Limit',
    start: 'Start analysis',
    scanned: (processed, total) => `Scanned ${count(processed)}${total ? ` / ${count(total)}` : ''}`,
    empty: 'Set the scope, then start the analysis. MEMORY USAGE is a sampled estimate, not an exact value.',
    summary: (keys, size) => `${count(keys)} ${plural(keys, 'key', 'keys')}, ${size} total`,
    sortNote: 'Sorted by sampled MEMORY USAGE estimates',
    columnMemory: 'Memory',
  },
}

export default tools

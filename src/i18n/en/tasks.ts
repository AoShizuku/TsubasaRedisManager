import type { Messages } from '../types'
import { count, plural } from '../helpers'

function keys(n: number): string {
  return `${count(n)} ${plural(n, 'key', 'keys')}`
}

function parts(items: [n: number, text: string][]): string {
  return items
    .filter(([n]) => n > 0)
    .map(([, text]) => text)
    .join(', ')
}

function summary(head: string, tail: string): string {
  return tail ? `${head}, ${tail}` : head
}

const tasks: Messages['tasks'] = {
  matched: (n) => `Matched ${keys(n)}`,
  ttlApplied: (succeeded, unchanged, failed) =>
    summary(
      `TTL set on ${keys(succeeded)}`,
      parts([
        [unchanged, `${count(unchanged)} unchanged`],
        [failed, `${count(failed)} failed`],
      ]),
    ),
  exported: (succeeded, skipped, failed) =>
    summary(
      `Exported ${keys(succeeded)}`,
      parts([
        [skipped, `${count(skipped)} skipped (no longer ${plural(skipped, 'exists', 'exist')})`],
        [failed, `${count(failed)} failed`],
      ]),
    ),
  importedKeys: (succeeded, skipped, failed) =>
    summary(
      `Imported ${keys(succeeded)}`,
      parts([
        [skipped, `${count(skipped)} skipped (already ${plural(skipped, 'exists', 'exist')}, not overwritten)`],
        [failed, `${count(failed)} failed`],
      ]),
    ),
  importedCommands: (failed) => `${count(failed)} ${plural(failed, 'command', 'commands')} failed`,
  bitCountIncomplete: (failed, chunks) =>
    `${count(failed)} of ${count(chunks)} ${plural(chunks, 'chunk', 'chunks')} failed; the count is incomplete`,
  atLine: (line, reason) => `Line ${count(line)}: ${reason}`,
  atBytes: (start, end, reason) => `Bytes ${start}-${end}: ${reason}`,
  skippedInTransaction: "Its transaction block (MULTI) was blocked, so this line didn't run",
  clone: {
    queued: 'Waiting for the transfer queue',
    connecting: 'Connecting and checking the target',
    reading: 'Reading the full snapshot',
    snapshotRead: 'Snapshot read; preparing to write the target',
    restoring: 'Writing the target; waiting for the server to confirm',
    completed: 'Key cloned',
    cancelled: "Clone cancelled; the target wasn't written",
    failed: 'Clone failed',
    uncertain: 'The result is unknown; check the target key',
    cancelling: "Cancelling the clone; the target hasn't been written",
  },
}

export default tasks

import type { Messages } from '../types'
import { count, plural } from '../helpers'

const entries = (n: number) => `${count(n)} ${plural(n, 'entry', 'entries')}`

const stream: Messages['stream'] = {
  tabs: {
    entries: 'Entries',
    groups: 'Consumer groups',
  },
  toolbar: {
    newestFirst: 'Newest first',
    oldestFirst: 'Oldest first',
    loaded: (loaded) => `${count(loaded)} loaded`,
    loadedOfTotal: (loaded, total) => `${count(loaded)} of ${count(total)} loaded`,
    trim: 'Trim…',
    add: 'Add entry',
  },
  readonlyHint: 'This connection is read-only',
  emptyStream: 'Empty stream (the key still exists)',
  loadFailed: 'Failed to load entries',
  columns: {
    fields: 'Fields',
    fieldCount: 'Count',
  },
  drawer: {
    title: 'Entry details',
    entry: (id) => `Entry ${id}`,
    entryField: (id, field) => `Entry ${id} · ${field}`,
    field: 'Field',
    value: 'Value',
    size: 'Size',
  },
  bulk: {
    selected: (n) => `{b}${count(n)}{/b} selected`,
    scope: (loaded) => `Limited to the ${count(loaded)} loaded ${plural(loaded, 'entry', 'entries')}`,
  },
  target: 'Target',
  refsSection: 'Consumer group references',
  entryCount: (n) => entries(n),
  pendingWarning: {
    unknown: "Couldn't read consumer groups, so it's unclear whether pending entries are affected",
    dangling: (groups, pending) =>
      `${count(groups)} consumer ${plural(groups, 'group has', 'groups have')} ${count(pending)} pending ` +
      `${plural(pending, 'entry', 'entries')} in total; deleting will leave ${plural(pending, 'it', 'them')} dangling`,
  },
  deleted: (n) => `Deleted ${entries(n)}`,
  idsPreviewMore: (head, more) => `${head}  …and ${count(more)} more`,
  delete: {
    title: 'Delete entries',
    submit: (n) => `Delete ${entries(n)}`,
    submitUpTo: (n) => `Delete up to ${entries(n)}`,
    tooMany: (max) => `You can delete at most ${entries(max)} at a time`,
    tooManyHint: 'Select fewer, or use "Trim…" to delete by range.',
    irreversible: "This can't be undone.",
    irreversibleWithWarning: (warning) => `This can't be undone. ${warning}.`,
    othersGone: (n) =>
      n === 1
        ? 'The other entry was already gone, likely deleted elsewhere just now.'
        : `The other ${count(n)} entries were already gone, likely deleted elsewhere just now.`,
    outcomeDetail: (kept, missing) =>
      [
        kept
          ? `${count(kept)} ${plural(kept, 'entry was', 'entries were')} kept by the policy: ` +
            `some consumer group hasn't read or acknowledged ${plural(kept, 'it', 'them')} yet.`
          : '',
        missing
          ? `${count(missing)} ${plural(missing, 'entry was', 'entries were')} already gone, likely deleted elsewhere just now.`
          : '',
      ]
        .filter(Boolean)
        .join(' '),
    warning: (warning, option) => `${warning}. To remove the references too, choose "${option}".`,
    entries: 'Entries',
    footer: "This can't be undone",
    deleting: 'Deleting…',
    idsArg: (n) => `<${count(n)} ${plural(n, 'ID', 'IDs')}>`,
  },
  add: {
    title: 'Add entry',
    idHint:
      '* lets the server generate the ID. An explicit ID must be greater than the largest ID this stream ' +
      'has ever generated, deleted entries included.',
    fields: 'Fields',
    rowsHint: (maxRows, maxMiB) =>
      `Field names may repeat. 1–${count(maxRows)} rows, up to ${maxMiB} MiB in total`,
    footer: "Appends to the end of the stream; creates the key if it doesn't exist",
    submit: 'Add',
    added: 'Entry added',
  },
  trim: {
    title: 'Trim stream',
    warning: (warning, option) => `${warning}. To remove the references too, choose "${option}"`,
    length: 'Current length',
    lengthFailed: 'Read failed',
    lengthLoading: 'Loading…',
    strategy: 'Strategy',
    maxLen: {
      label: 'Keep the newest entries',
      input: 'Entries to keep',
      sentence: 'Keep the newest {input} entries and delete older ones',
    },
    minId: {
      label: 'Delete entries before an ID',
      input: 'Minimum ID to keep',
      sentence: 'Delete entries before {input}',
      placeholder: '<ms>-<seq>',
    },
    nothingToDelete: "Length doesn't exceed the number to keep; nothing will be deleted",
    willDelete: (n, upTo, skipsUnacked) =>
      `Will delete ${upTo ? 'up to ' : ''}{b}${count(n)}{/b} ${plural(n, 'entry', 'entries')}` +
      (skipsUnacked
        ? '; entries not yet acknowledged by every consumer group are skipped, so more than the number to keep may remain'
        : ''),
    lengthUnknown: "Length unknown; can't estimate how many entries will be deleted",
    minIdNote: 'All entries before this ID are deleted; the ID itself is kept. No count estimate.',
    earliestLoaded: (id) => `The earliest loaded entry is {code}${id}{/code}.`,
    precision: 'Precision',
    approximate: 'Approximate trimming ({code}~{/code})',
    approximateNote:
      'The server only removes whole internal nodes, so fewer entries than estimated may be deleted, possibly none.',
    exactNote: 'Trims exactly to the given point.',
    footer: "Deleted entries can't be recovered",
    submit: {
      minId: 'Delete all entries before this ID',
      maxLen: 'Delete excess entries',
      likelyNothing: 'Trim (likely deletes nothing)',
      nothing: 'Trim (deletes nothing)',
      oldestUpTo: (n) => `Delete up to ${count(n)} oldest ${plural(n, 'entry', 'entries')}`,
      oldest: (n) => (n === 1 ? 'Delete the oldest entry' : `Delete the ${count(n)} oldest entries`),
    },
    nothingDeleted: 'Trim complete; no entries were deleted',
  },
  refPolicy: {
    keepRef: {
      label: 'Delete entries, keep references',
      effect:
        "Same as XDEL: references in consumer groups' pending entries lists stay, " +
        'and consumers that later claim them get empty entries.',
    },
    delRef: {
      label: 'Delete entries and remove references from all consumer groups',
      effect:
        "References in every group's pending entries list are removed too: " +
        "unprocessed entries won't be delivered again or left dangling.",
    },
    acked: {
      label: 'Only delete entries acknowledged by all consumer groups',
      effect: "Entries that some group hasn't read or acknowledged yet are skipped; the rest are deleted.",
    },
  },
  validate: {
    idFormat: 'ID must be <ms>-<seq>, each part a non-negative integer',
    idFormatOrMs: 'ID must be <ms> or <ms>-<seq>, each part a non-negative integer',
    idPartTooLarge: (max) => `Each part of the ID can be at most ${max}`,
    xaddIdEmpty: 'Enter an ID, or * to let the server generate one',
    idZero: 'ID must be greater than 0-0',
    idEmpty: 'Enter an ID',
    maxLenEmpty: 'Enter how many entries to keep',
    maxLenFormat: 'Number of entries to keep must be a non-negative integer',
    maxLenTooLarge: (max) => `Can't keep more than ${max} entries`,
    fieldCount: (max) => `An entry needs 1 to ${count(max)} fields`,
  },
}

export default stream

import { count, plural } from '../helpers'
import type { Messages } from '../types'

/** `3 entries` / `1 entry`. */
const entries = (n: number) => `${count(n)} ${plural(n, 'entry', 'entries')}`

const streamGroups: Messages['streamGroups'] = {
  groupGone: 'The consumer group no longer exists; it may have just been deleted elsewhere',
  consumerGone: 'The consumer no longer exists; it may have just been deleted elsewhere',
  noConsumers: 'This group has no consumers yet',
  noPending: 'No pending entries',
  idsPreview: (head, more) => `${head}  …and ${count(more)} more`,
  inactiveNever: 'Never',

  command: {
    group: '<group>',
    consumer: '<consumer>',
    ids: (n) => `<${count(n)} ${plural(n, 'ID', 'IDs')}>`,
  },

  form: {
    group: 'Group',
    entries: 'Entries',
    entryCount: (n) => entries(n),
    claimTo: 'New owner',
    claimFooter: 'Changes the owner and idle time; delivery count stays the same',
    claiming: 'Claiming…',
    durationAside: (duration) => `(${duration})`,
    idPlaceholder: '<ms>-<seq>',
  },

  idleUnit: {
    seconds: 's',
    minutes: 'min',
    hours: 'h',
  },

  parse: {
    idleNotInteger: 'Idle time must be a non-negative integer',
    idleTooLarge: 'Idle time is too large',
    claimIdleNotInteger: 'Minimum idle time must be a non-negative integer (ms)',
    minIdleRequired: 'Minimum idle time is required',
    minIdleNotInteger: 'Minimum idle time must be a non-negative integer',
    minIdleTooLarge: 'Minimum idle time is too large',
    limitRange: (max) => `Entries to claim must be an integer from 1 to ${count(max)}`,
  },

  shortfall: {
    ack: (missing) =>
      `${count(missing)} other ${plural(missing, 'entry was', 'entries were')} no longer in the pending list: ` +
      "possibly just acknowledged elsewhere, or deleted and cleared by the server during someone else's claim.",
    claim: (missing) =>
      `${count(missing)} other ${plural(missing, 'entry was', 'entries were')} not claimed: possibly already acknowledged, ` +
      'or redelivered or claimed by someone else since being read (which resets the idle time below the minimum), ' +
      'or deleted.',
    nack: (missing) =>
      `${count(missing)} other ${plural(missing, 'entry was', 'entries were')} no longer in the pending list ` +
      '(possibly just acknowledged elsewhere) and not released.',
  },

  nackModes: {
    silent: {
      label: 'Release, not counted as a failure',
      effect: 'Delivery count goes down by one, undoing this delivery as if it never happened.',
    },
    fail: {
      label: 'Release, counted as a failure',
      effect:
        'Delivery count stays the same: this delivery counts, and consumers that detect dead letters ' +
        'by delivery count will count it as a retry.',
    },
    fatal: {
      label: 'Mark as permanently failed',
      effect:
        'Delivery count is set to the maximum (shown as "Permanently failed" in the table): consumers that detect ' +
        'dead letters by delivery count will treat it as past any retry limit.',
    },
  },

  ackRefPolicies: {
    acked: {
      label: 'Only delete if all other groups have acknowledged',
      effect:
        'Entries are deleted only once every other consumer group has read and acknowledged them. Otherwise ' +
        "they're acknowledged in this group and kept; other groups are unaffected.",
    },
    keepRef: {
      label: "Acknowledge and delete, keep other groups' references",
      effect:
        "Entries are always deleted. Other groups' pending lists keep their references, so consumers in those " +
        'groups will later claim empty entries.',
    },
    delRef: {
      label: "Acknowledge and delete, remove other groups' references",
      effect:
        "Entries are always deleted and their references removed from every group's pending list: entries other " +
        "groups haven't finished processing are dropped too and won't be delivered again.",
    },
  },

  ackDeleteNote: {
    title: (deleted) => `Acknowledged and deleted ${entries(deleted)}`,
    titleKept: (acked, deleted) => `Acknowledged ${entries(acked)}, deleted ${count(deleted)} of them`,
    referenced: (referenced) =>
      `${entries(referenced)} ${plural(referenced, 'was', 'were')} acknowledged but kept in the stream per the ` +
      `policy: other consumer groups haven't read or acknowledged ${plural(referenced, 'it', 'them')} yet.`,
    missing: (missing) =>
      `${entries(missing)} ${plural(missing, 'was', 'were')} no longer in this group's pending list and ` +
      'neither acknowledged nor deleted: possibly just acknowledged elsewhere.',
  },

  columns: {
    group: 'Group',
    consumer: 'Consumer',
    consumers: 'Consumers',
    pending: 'Pending',
    entriesRead: 'Entries read',
    entriesReadTitle: 'Entries this group has read (entries-read). Shows — when the reply lacks it',
    lag: 'Lag',
    lagTitle:
      "Entries not yet delivered to this group (lag). Shows — when the server can't compute it " +
      '(e.g. after deletions) or the reply lacks it',
    lastDeliveredId: 'Last delivered ID',
    idle: 'Idle',
    consumerIdleTitle:
      "The server's raw idle value: time since the last read or claim attempt on newer versions, " +
      'since the last delivery on older ones',
    inactive: 'Inactive',
    inactiveTitle:
      'Time since the last successful read or claim (inactive). "Never" = none yet; ' +
      'shows — when the reply lacks it',
    owner: 'Owner',
    entryIdleTitle: 'Time since this entry was last delivered or claimed. Released (XNACK) entries show "Claimable now"',
    deliveries: 'Deliveries',
  },

  panel: {
    segmentConsumers: 'Consumers',
    segmentPending: 'Pending entries',
    pickHint: 'Select a consumer group to see its consumers and pending entries',
    create: 'New consumer group…',
    loadingGroups: 'Loading consumer groups…',
    groupsFailed: 'Failed to load consumer groups',
    noGroups: 'This stream has no consumer groups',

    summaryLoading: 'Loading pending summary…',
    summaryFailed: 'Failed to load pending summary',
    summary: (total, minId, maxId) => `${count(total)} pending, IDs {code}${minId}{/code} … {code}${maxId}{/code}`,

    autoclaim: 'Claim idle entries…',
    autoclaimTitle: "Move entries from this group's whole pending list to one consumer, by idle time",
    setId: 'Set read position…',
    setIdTitle: 'Change where this group reads from next',
    destroy: 'Delete group',
    collapse: 'Hide details',
    blocked: (action, reason) => `"${action}" is unavailable: ${reason}`,

    loadingConsumers: 'Loading consumers…',
    consumersFailed: 'Failed to load consumers',
    showOwned: 'Show its pending entries',
    deleteConsumer: 'Delete consumer',

    ownerFilter: 'Filter by owner',
    ownerAll: 'All',
    ownerOption: (name, pending) => `${name} (${count(pending)})`,
    ownerGone: (name) => `${name} (gone)`,
    idleAtLeast: 'Idle at least',
    idleAny: 'Any',
    minIdle: 'Minimum idle time',
    idleUnit: 'Idle time unit',
    idleInvalidUnfiltered: (reason) => `${reason}; the table still shows results without an idle filter`,
    idleInvalidKept: (reason, duration) => `${reason}; the table still shows entries idle at least ${duration}`,
    loaded: (loaded) => `${count(loaded)} loaded`,
    loadedOfTotal: (loaded, total) => `${count(loaded)} of ${count(total)} loaded`,
    loadedScanned: (loaded, scannedTo) => `${count(loaded)} loaded, scanned up to {code}${scannedTo}{/code}`,

    pendingFailed: 'Failed to load pending entries',
    loadPendingFailed: 'Failed to load pending entries',
    noMatchingPending: 'No pending entries match the filter',
    loadingPending: 'Loading pending entries…',
    scannedNoMatch: (scannedTo) => `Scanned up to {code}${scannedTo}{/code}, no matching pending entries yet`,
    releasedOwner: 'No owner (released)',
    claimableNow: 'Claimable now',
    claimableNowTitle: 'Last delivery time was reset to 0: any claim gets it immediately',
    fatal: 'Permanently failed',
    fatalTitle: 'Marked as permanently failed (XNACK FATAL)',

    checked: (n) => `{b}${count(n)}{/b} selected`,
    loadedScope: (loaded) => `of ${count(loaded)} loaded`,
    claim: 'Claim…',
    nack: 'Release…',
    ackDelete: 'Acknowledge and delete…',
    ackDeleteTitle: 'Acknowledge these entries and delete them from the stream per the chosen policy',
    ack: (n) => `Acknowledge ${count(n)}`,

    tooMany: {
      ack: (max) => `You can acknowledge at most ${entries(max)} at a time`,
      claim: (max) => `You can claim at most ${entries(max)} at a time`,
      nack: (max) => `You can release at most ${entries(max)} at a time`,
      ackDelete: (max) => `You can acknowledge and delete at most ${entries(max)} at a time`,
    },
    tooManyDetail: 'Select fewer entries.',

    ackConfirmTitle: 'Acknowledge entries (XACK)',
    ackConfirmBody: (n, group) =>
      `${plural(n, 'This entry', `These ${count(n)} entries`)} will be removed from the pending list of consumer ` +
      `group "${group}" and never delivered to any consumer in this group again. This can't be undone. ` +
      plural(n, "The entry itself isn't deleted and stays in the stream.", "The entries themselves aren't deleted and stay in the stream."),
    ackFailed: 'Acknowledge failed',
    acked: (n) => `Acknowledged ${entries(n)}`,
    claimed: (n, consumer) => `Claimed ${entries(n)} for "${consumer}"`,
    released: (n) => `Released ${entries(n)}`,
    markedFatal: (n) => `Marked ${entries(n)} as permanently failed`,
    nackIncomplete: "Release didn't fully complete; pending entries reloaded",

    created: 'Consumer group created',
    loadGroupsFailed: 'Failed to load consumer groups',
    setIdToTail: (group) => `Read position of consumer group "${group}" set to the end`,
    setIdToHead: (group) => `Read position of consumer group "${group}" set to the start`,
    setIdToId: (group, id) => `Read position of consumer group "${group}" set to ${id}`,

    destroyBody: (group, consumers) =>
      `Consumer group "${group}" will be deleted along with its ${count(consumers)} ` +
      `${plural(consumers, 'consumer', 'consumers')} and its pending list. This can't be undone. ` +
      "It has no pending entries right now. The entries themselves aren't deleted and stay in the stream.",
    destroyBodyPending: (group, consumers, pending) =>
      `Consumer group "${group}" will be deleted along with its ${count(consumers)} ` +
      `${plural(consumers, 'consumer', 'consumers')} and its pending list. This can't be undone. ` +
      `It currently has ${count(pending)} pending ${plural(pending, 'entry', 'entries')}, which will be discarded ` +
      "with the group and never delivered to any consumer. The entries themselves aren't deleted and stay in the stream.",
    destroyFailed: 'Failed to delete consumer group',
    destroyed: 'Consumer group deleted',

    loadConsumersFailed: 'Failed to load consumers',
    deleteConsumerBody: (consumer) =>
      `Consumer "${consumer}" has no pending entries. Deleting it removes it from this group's consumer list.`,
    deleteConsumerBodyPending: (consumer, pending) =>
      `Consumer "${consumer}" currently owns ${count(pending)} pending ${plural(pending, 'entry', 'entries')}. ` +
      `Deleting the consumer erases ${plural(pending, 'it', 'them')} from the pending list outright: ` +
      `${plural(pending, "it isn't", "they aren't")} handed to another consumer and will never be delivered to any ` +
      "consumer in this group again. This can't be undone. To keep " +
      `${plural(pending, 'it', 'them')}, first click "Show its pending entries" on this row, select ` +
      `${plural(pending, 'it', 'them')} and claim ${plural(pending, 'it', 'them')} for another consumer.`,
    deleteConsumerConfirmPending: (pending) => `Delete and discard ${count(pending)} pending`,
    deleteConsumerFailed: 'Failed to delete consumer',
    consumerDeleted: (consumer) => `Deleted consumer "${consumer}"`,
    dropped: (dropped) => `Discarded ${count(dropped)} pending ${plural(dropped, 'entry', 'entries')} with it`,
    droppedMore: (dropped) =>
      `Discarded ${count(dropped)} pending ${plural(dropped, 'entry', 'entries')} with it ` +
      '(more than read before deleting: it was delivered more entries in the meantime)',
  },

  create: {
    title: 'New consumer group',
    creating: 'Creating…',
    name: 'Name',
    namePlaceholder: 'Consumer group name',
    nameTaken: 'A consumer group with this name already exists',
    nameHint: 'The name is encoded as UTF-8; leading and trailing spaces are part of it.',
    start: 'Start delivering from',
    tail: 'New entries only',
    tailOption: 'New entries only ({code}${/code})',
    tailNote: 'None of the entries already in the stream will be delivered to this group.',
    head: 'All existing entries from the start',
    headOption: 'All existing entries from the start ({code}0{/code})',
    headNote:
      "All entries already in the stream will be delivered to this group's consumers, followed by new entries as usual.",
    after: 'After a specific ID',
    afterId: 'Start ID',
    afterNote: "Entries with a greater ID are delivered to this group; this one and earlier ones aren't.",
    footer: "Fails if the key doesn't exist; it won't be created",
  },

  setId: {
    title: 'Set read position',
    current: 'Current',
    currentLag: (lag) => `(${entries(lag)} behind)`,
    currentHint:
      'ID of the last entry delivered to this group (last-delivered-id); the group continues from the entry after it',
    target: 'New position',
    id: 'Specific ID',
    idInput: 'New read position',
    head: 'Back to the start',
    headOption: 'Back to the start ({code}0{/code})',
    tail: 'Jump to the end',
    tailOption: 'Jump to the end ({code}${/code})',
    effect: 'Effect',
    effectNone: "Enter a new position to see what it will do.",
    effectSame: 'Same as the current position; nothing changes.',
    effectBackToHead: (current) => `Entries with an ID up to {code}${current}{/code} will be delivered to this group again.`,
    effectBack: (target, current) =>
      `Entries with an ID greater than {code}${target}{/code} and up to {code}${current}{/code} ` +
      'will be delivered to this group again.',
    effectForward: (current, target) =>
      `Entries with an ID greater than {code}${current}{/code} and up to {code}${target}{/code} will never reach this group.`,
    effectTail:
      'Every entry not yet delivered to this group is skipped and will never reach it; from now on it only gets new entries.',
    effectTailLag: (lag) => `It was {b}${count(lag)}{/b} ${plural(lag, 'entry', 'entries')} behind when opened.`,
    effectUnknown: "The current position can't be parsed, so the direction is unknown.",
    redeliverNote:
      'Any of them still in the pending list go to whichever consumer reads them again, with the delivery count reset to 1.',
    pendingUntouched:
      'The pending list is untouched: delivered but unacknowledged entries stay with their current owners.',
    footer: 'Only changes where this group reads from next',
    setting: 'Setting…',
    submitBack: 'Move back and redeliver',
    submitForward: 'Move forward and skip',
    submitTail: 'Jump to the end',
  },

  claim: {
    title: 'Claim pending entries',
    minIdle: 'Minimum idle time',
    minIdleRow: 'Only claim entries idle for at least {input} ms',
    minIdleInput: 'Minimum idle time (ms)',
    allReleasedNote: (duration) =>
      'All selected entries have been released: their last delivery time is 0, so any value here ' +
      `(up to decades) will claim them. The default of ${duration} is an optimistic check: entries claimed by ` +
      "someone else in the meantime have their idle time reset and won't be taken over. Enter 0 to claim " +
      'regardless of idle time.',
    defaultNote: (duration) =>
      `The default is the smallest idle time among the selected entries when they were read (${duration}). ` +
      'Idle time only grows unless an entry is redelivered or claimed by someone else, so this is an optimistic ' +
      "check: it only claims entries nobody has touched since you saw them. Enter 0 to claim regardless of idle time.",
    releasedNote: (released) =>
      plural(
        released,
        `${count(released)} released entry ignores this value and will be claimed anyway.`,
        `${count(released)} released entries ignore this value and will be claimed anyway.`,
      ),
    submit: (n) => `Claim ${entries(n)}`,
  },

  autoclaim: {
    title: 'Claim idle entries',
    groupHint:
      "Scans this group's entire pending list in ID order, ignoring the selection: entries idle long enough " +
      'move to the consumer below, whoever owns them now.',
    conditions: 'Conditions',
    minIdleRow: 'Only claim entries idle for at least {input}',
    required: 'Required',
    minIdle: 'Minimum idle time',
    idleUnit: 'Idle time unit',
    zeroNote:
      '0 claims every pending entry, including ones being processed: by the time the original owner ' +
      "acknowledges, the entry is already someone else's.",
    idleNote:
      'Idle time is the time since the entry was last delivered or claimed. Released (XNACK) entries are ' +
      'claimed regardless of idle time.',
    limitRow: 'Claim at most {input} entries',
    limit: 'Maximum entries to claim',
    claimed: (n) => `Claimed ${entries(n)}`,
    cleaned: (n) =>
      `Cleaned up ${count(n)} dangling ${plural(n, 'reference', 'references')} to deleted entries`,
    finished: 'The pending list has been fully scanned.',
    unfinished: (cursor) =>
      'Not finished: reached the claim limit or the scan limit for this run. ' +
      `Click "Continue" to resume from {code}${cursor}{/code}.`,
    rescan: 'Scan again from the start',
    submit: 'Claim',
    loop: (command, limit) => `${command} (looped, up to ${entries(limit)})`,
    loopUnknown: (command) => `${command} (looped, up to … entries)`,
  },

  nack: {
    title: 'Release pending entries',
    mode: 'How to release',
    always: 'All three modes',
    alwaysOwner: 'Clears the owner: these entries no longer belong to any consumer.',
    alwaysClaimable:
      'Resets the last delivery time to 0: any later claim ("Claim…", "Claim idle entries…") gets them ' +
      'immediately, regardless of minimum idle time.',
    alwaysHead: 'Moves them to the head of the pending list, so they are delivered again first.',
    alwaysKept: "Keeps them in the pending list; the entries themselves aren't deleted either.",
    footer: "Entries not in the pending list aren't counted",
    releasing: 'Releasing…',
    submit: (n) => `Release ${entries(n)}`,
    submitFatal: (n) => `Mark ${entries(n)} as permanently failed`,
  },

  ackDelete: {
    title: 'Acknowledge and delete entries',
    thisGroup: 'In this group',
    thisGroupEffect:
      'These entries are removed from the pending list and never delivered to any consumer in this group again. ' +
      'This can\'t be undone (same as "Acknowledge"). Every policy acknowledges first.',
    others: 'Entries and other groups',
    otherGroups: (otherGroups) =>
      `This stream has {b}${count(otherGroups)}{/b} other consumer ${plural(otherGroups, 'group', 'groups')}.`,
    noOtherGroups:
      'This stream has no other consumer groups, so all three policies do the same: acknowledge, then delete the entries.',
    footer: "Deleted entries can't be recovered",
    submit: (n) => `Acknowledge and delete ${entries(n)}`,
  },

  picker: {
    existing: 'Existing consumer',
    option: (consumer, pending) => `${consumer} (${count(pending)} pending)`,
    loading: "Loading this group's consumers…",
    failed:
      "Couldn't load this group's consumers, so you can only enter a name. If it matches an existing consumer, " +
      'the entries are claimed for that consumer.',
    newName: 'New name',
    newNamePlaceholder: 'Consumer name',
    newNameInput: 'New consumer name',
    sameName: 'A consumer with this name exists; the entries will be claimed for it.',
    newNameHintUnknown:
      "The name is encoded as UTF-8; leading and trailing spaces are part of it. The server creates the consumer if it doesn't exist.",
    newNameHint:
      'The server will create this consumer. The name is encoded as UTF-8; leading and trailing spaces are part of it.',
  },
}

export default streamGroups

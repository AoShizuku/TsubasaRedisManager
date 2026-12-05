import type { Messages } from '../types'
import { count, plural } from '../helpers'

const fields = (n: number) => `${count(n)} ${plural(n, 'field', 'fields')}`

const ttl: Messages['ttl'] = {
  heading: 'TTL',
  readonlyTitle: "This connection is read-only; the TTL can't be changed",
  editTitle: 'Click to change the TTL',
  expiresAt: (at) => `Expires at {b}${at}{/b}`,
  keyWillPersist: 'The key will no longer expire',
  apply: 'Apply',
  updated: 'TTL updated',
  updateFailed: 'Failed to set TTL',

  mode: {
    relative: 'Expire in',
    relativeAria: 'Expire after a duration',
    absolute: 'Expire at',
    absoluteAria: 'Expire at a specific time',
    presets: 'Presets',
  },
  unit: {
    second: 'sec',
    minute: 'min',
    hour: 'hr',
    day: 'day',
  },
  preset: {
    minute: (amount) => `${amount}m`,
    hour: (amount) => `${amount}h`,
    day: (amount) => `${amount}d`,
  },

  condition: {
    heading: 'Condition',
    always: 'Always',
    nx: 'Only if no TTL is set',
    gt: 'Only if it extends the current TTL',
    lt: 'Only if it shortens the current TTL',
    none: (command) => `${command} takes no condition`,
  },

  problem: {
    tooShort: 'TTL must be at least 1 second',
    notFuture: 'The expiry time must be in the future',
    pastYear9999: "The expiry time can't be later than the year 9999",
  },

  field: {
    heading: 'Field TTL',
    editTitle: "Click to change this field's TTL",
    willPersist: 'The field will no longer expire',
    expired: 'Expired',
    removed: 'TTL removed',
    alreadyPersistent: 'The field already has no TTL',
    conditionNotMet: 'Condition not met; TTL unchanged',
    deleted: 'Field deleted',
    deletedDetail: 'The expiry time had already passed, so the server deleted the field right away',
    missing: 'Field no longer exists',
    missingDetail: 'It may have expired or been deleted by another client',
    summary: {
      applied: (n) => `TTL set on ${fields(n)}`,
      removed: (n) => `TTL removed from ${fields(n)}`,
      conditionNotMet: (n) => `${count(n)} skipped (condition not met)`,
      alreadyPersistent: (n) => `${count(n)} already had no TTL`,
      deleted: (n) => `${count(n)} deleted (expiry already passed)`,
      missing: (n) => `${count(n)} no longer ${plural(n, 'exists', 'exist')}`,
      separator: ', ',
      missingDetail: 'Fields that no longer exist may have expired or been deleted by another client',
    },
  },

  fieldDialog: {
    title: 'Set field TTL',
    scope: 'Scope',
    fields: 'Fields',
    selected: (n) => `${fields(n)} selected`,
    loadedOnly: 'Loaded fields only',
    remove: 'Remove TTL',
    submit: 'Set TTL',
    submitImminent: (n, span) => `Set TTL (${fields(n)} will be gone in ${span})`,
    pastMeansDelete: (problem, n) => `${problem} — that would delete ${fields(n)} immediately`,
    willPersist: (n) => `${fields(n)} will no longer expire`,
    willExpire: (n, at) => `${fields(n)} will expire at {b}${at}{/b}`,
  },

  addField: {
    title: 'Add field',
    field: 'Field',
    value: 'Value',
    persistHint:
      "The field won't expire. If a field with this name already exists, only its value is updated and its TTL is kept",
    saving: 'Saving…',
  },
}

export default ttl

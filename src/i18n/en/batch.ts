import type { Messages } from '../types'
import { count, plural } from '../helpers'

const keys = (n: number | null) => (n === null ? 'matching keys' : `${count(n)} ${plural(n, 'key', 'keys')}`)
/** 句首用。 */
const Keys = (n: number | null) => (n === null ? 'Matching keys' : keys(n))

const batch: Messages['batch'] = {
  scope: {
    heading: 'Scope',
    selected: (n) => `{b}${count(n)}{/b} selected ${plural(n, 'key', 'keys')}`,
    noneSelected: '(no keys selected)',
    pattern: 'Match pattern',
    patternPlaceholder: 'e.g. cache:page:*',
    estimated: (n) => `Dry run matched {b}${count(n)}{/b} ${plural(n, 'key', 'keys')}`,
    unknown: 'Count unknown. You can stop it from the status bar at any time',
  },

  dryRun: 'Dry run',
  dryRunIncomplete: "Dry run didn't finish",
  dryRunFailed: 'Dry run failed',

  delete: {
    title: 'Bulk delete keys',
    dryRunTitle: 'Scan without deleting anything; just count the keys that would be deleted',
    wipeDb: (db) => `Delete all keys in db${db}`,
    wipeCurrentDb: 'Delete all keys in the current DB',
    allMatching: 'Delete all matching keys (count unknown)',
    submit: (n) => `Delete ${keys(n)}`,
    patternPlaceholder: '<pattern>',
    warning: "These keys are deleted immediately and can't be restored",
    failed: 'Bulk delete failed',
    stopped: (n) => `Stopped after deleting ${keys(n)}`,
    done: (n) => `Deleted ${keys(n)}`,
  },

  ttl: {
    title: 'Bulk set TTL',
    dryRunTitle: 'Scan without changing anything; just count the keys that would be affected',
    persist: 'Remove TTL',
    submit: 'Set TTL',
    submitImminent: (affected, span) => `Set TTL (${keys(affected)} will be gone in ${span})`,
    pastMeansDelete: (problem, affected) => `${problem} — that would delete ${keys(affected)} immediately`,
    willPersist: (affected) => `${Keys(affected)} will no longer expire`,
    willExpire: (affected, at) => `${Keys(affected)} will expire at {b}${at}{/b}`,
    failed: 'Failed to bulk set TTL',
    stopped: (n) => `Stopped after setting TTL on ${keys(n)}`,
    doneSet: (n) => `TTL set on ${keys(n)}`,
    doneUnchanged: (n) => `${count(n)} unchanged`,
    doneFailed: (n) => `${count(n)} failed`,
  },
}

export default batch

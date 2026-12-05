import type { Messages } from '../types'

const common: Messages['common'] = {
  ok: 'OK',
  cancel: 'Cancel',
  save: 'Save',
  delete: 'Delete',
  close: 'Close',
  edit: 'Edit',
  open: 'Open',
  copy: 'Copy',
  refresh: 'Refresh',
  retry: 'Retry',
  continue: 'Continue',
  stop: 'Stop',
  export: 'Export…',
  keepSearching: 'Keep searching',
  loading: 'Loading…',
  processing: 'Working…',
  loadMore: 'Load more',
  clearSelection: 'Clear selection',
  saved: 'Saved',
  deleted: 'Deleted',
  copied: 'Copied',
  saveFailed: 'Save failed',
  deleteFailed: 'Delete failed',
  copyFailed: 'Copy failed',
  loadFailed: 'Load failed',
  binary: 'Binary',
  readonly: 'Read-only',
  noExpiry: 'No expiry',

  readonlyConnection: 'This connection is read-only',
  clusterDbOnly: 'Cluster mode only has db0',
  importReadonly: "Can't import: this connection is read-only",

  newConnection: 'New connection',
  settings: 'Settings',

  target: 'Target',

  newKey: 'New key…',
  cloneKey: 'Clone key…',
  copyKeyName: 'Copy key name',
  copyBase64: 'Copy as Base64',

  deleteKeyTitle: 'Delete key?',
  deleteIrreversible: "This can't be undone.",
  binaryKeyDetail: (label) => `${label} (binary)`,

  listSeparator: ', ',
  sentenceGap: ' ',
  withDetail: (message, detail) => `${message}: ${detail}`,
}

export default common

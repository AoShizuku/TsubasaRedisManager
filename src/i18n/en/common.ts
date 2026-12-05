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
  loading: 'Loading…',
  processing: 'Working…',
  loadMore: 'Load more',
  clearSelection: 'Clear selection',
  saved: 'Saved',
  deleted: 'Deleted',
  saveFailed: 'Save failed',
  deleteFailed: 'Delete failed',
  copyFailed: 'Copy failed',
  binary: 'Binary',
  readonly: 'Read-only',
  noExpiry: 'No expiry',
  listSeparator: ', ',
  withDetail: (message, detail) => `${message}: ${detail}`,
}

export default common

import type { Messages } from '../types'
import { count } from '../helpers'

const keyWrite: Messages['keyWrite'] = {
  titleCreate: 'New key',
  titleClone: 'Clone key',
  section: {
    source: 'Source',
    target: 'Target',
    content: 'Initial content',
    after: 'When done',
    task: 'Clone task',
  },
  sourceHint: "Copies the server's full data at run time; unsaved edits aren't included in the copy.",
  connection: 'Connection',
  currentConnection: 'Current connection',
  connectionHint:
    'The target verifies the serialization format once it has all the data. Stops if the key exists or the format is incompatible.',
  db: 'Database',
  targetDb: 'Target database',
  clusterDbOnly: 'Cluster mode only has db0',
  keyName: 'Key name',
  binaryNamePlaceholder: 'New key name (text)',
  binaryNameHint: "The source key is binary, so its name can't be reused. Enter a text key name.",
  emptyNameHint: 'The name is an empty string; a key with an empty name will be created.',
  type: 'Type',
  initialValue: 'Initial value',
  streamHint: 'Written as the first entry; the server assigns the ID',
  rowsHint: (max) => `At least 1 row, up to ${count(max)}`,
  preserveSame: "Keep the source key's expiry time (keys with no expiry stay that way)",
  preserveCross: 'Keep the remaining TTL, minus transfer time (keys with no expiry stay that way)',
  openAfter: 'Open the copy',
  status: 'Status',
  runningHint: 'You can close this window and check the result later from "Clone tasks" in the status bar.',
  sourceClosed: 'The source session is closed. Reconnect and try again.',
  targetReadonly: "The target session is read-only and can't be written to.",

  checkTarget: 'Check target key',
  openExisting: 'Open existing key',
  openCopy: 'Open copy',
  noOverwrite: 'Stops if the target key already exists; existing data is never overwritten',
  stopClone: 'Stop clone',
  background: 'Run in background',
  clone: 'Clone',
  createAndOpen: 'Create and open',

  stopFailed: 'Failed to stop clone',
  filteredHint: "The list keeps its current filter. If the new key isn't shown, search for its full name",
  created: 'Key created',

  error: {
    sourceClosed: 'The source session is closed; reconnect and try again',
    invalidDb: 'Invalid target database',
    chooseConnection: 'Choose a target connection',
    targetClosed: 'The target session is closed; reconnect to view the key',
    targetMissing:
      "The target key doesn't exist right now. You can submit again; if the earlier request lands later, the existing-key check prevents an overwrite.",
    targetExists:
      "The target key exists. Open it to check the content; its existence alone doesn't show whether this operation created it.",
    targetReadonly: "The target database session is read-only and can't be written to",
    writtenRefreshFailed: (detail) =>
      `The key was written, but the view failed to refresh. Open the target to check. ${detail}`,
    uncertain: (detail) => `Result unknown. Check the target key first. ${detail}`,
  },

  invalid: {
    base64: 'Invalid Base64. Check your input',
    rowCount: (max) => `Initial content needs 1 to ${count(max)} rows`,
    duplicateField: 'Duplicate field. Keep one initial value per field',
    duplicateMember: 'Duplicate member. Check the initial content',
    score: (row) => `Invalid score in row ${row}`,
    ttl: 'Enter a valid TTL; a relative TTL must be greater than zero',
  },

  bytes: {
    formatLabel: (label) => `${label} input format`,
    textTitle: 'UTF-8 text input. Click to switch to Base64',
    base64Title: 'Base64 input. Click to switch to UTF-8 text',
    convertFailed: "Can't convert the content. Check the Base64; keep non-UTF-8 bytes as Base64",
  },

  rows: {
    field: 'Field',
    value: 'Value',
    member: 'Member',
    fieldN: (row) => `Field ${row}`,
    valueN: (row) => `Value ${row}`,
    memberN: (row) => `Member ${row}`,
    remove: (row) => `Remove row ${row}`,
    add: 'Add row',
  },
}

export default keyWrite

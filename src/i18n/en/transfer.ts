import type { Messages } from '../types'
import { count, plural } from '../helpers'

function keys(n: number): string {
  return `${count(n)} ${plural(n, 'key', 'keys')}`
}

function commands(n: number): string {
  return `${count(n)} ${plural(n, 'command', 'commands')}`
}

const transfer: Messages['transfer'] = {
  file: {
    unset: 'No file chosen',
    choose: 'Choose…',
    change: 'Change…',
  },
  filters: {
    keyBackup: 'Key backup (CSV)',
    commandFile: 'Command file',
    allFiles: 'All files',
  },

  export: {
    title: 'Export keys',
    saveTo: 'Save to',
    submit: 'Export',
    submitCount: (n) => `Export ${keys(n)}`,
    patternPlaceholder: '<pattern>',
    note: 'One line per key with its serialized value and remaining TTL; "Import" restores them as is',
    pickFailed: 'Failed to open the save dialog',
  },

  import: {
    title: 'Import',
    readonlyBanner:
      "This connection is read-only, so you can't import into it. Importing writes data; to import, turn off read-only in the connection settings and reopen the connection.",
    format: 'File format',
    keys: 'Key backup (DUMP)',
    keysHint: 'The CSV that "Export" produces, one key per line; each key is restored with its original value and remaining TTL',
    commands: 'Command file',
    commandsHint:
      'Plain text, one Redis command per line, run in order; a failing line counts as one failure and the rest still run. Commands that change session state are rejected (e.g. {code}SELECT{/code}, {code}MULTI{/code}, {code}SUBSCRIBE{/code}), and nothing from {code}MULTI{/code} through {code}EXEC{/code} runs',
    file: 'File',
    existing: 'Existing keys',
    replace: 'Overwrite existing keys',
    replaceOn: "Existing keys are replaced entirely by the values in the file; their old values can't be recovered",
    replaceOff: 'Existing keys are left as they are and counted as "skipped"',
    noteOverwrite: "Existing keys will be overwritten; this can't be undone",
    noteKeys: "Existing keys won't be changed",
    noteCommands: 'Commands in the file run exactly as written; make sure you trust where it came from',
    commandsPreview: '<each line of the file, run as is>',
    submit: 'Import',
    submitOverwrite: 'Import and overwrite existing keys',
    submitCommands: 'Run command file',
    pickKeys: 'Choose a key backup',
    pickCommands: 'Choose a command file',
    pickFailed: 'Failed to open the file dialog',
    failed: 'Import failed',
  },

  toast: {
    failed: {
      export: 'Export failed',
      importKeys: 'Import failed',
      importCommands: 'Failed to import commands',
    },
    exported: (n) => `Exported ${keys(n)}`,
    imported: (n) => `Imported ${keys(n)}`,
    ranCommands: (n) => `Ran ${commands(n)}`,
    exportStopped: 'Export stopped; no file was created',
    importStopped: (n) => `Stopped after importing ${keys(n)}`,
    commandsStopped: (n) => `Stopped after running ${commands(n)}`,
    skippedGone: (n) => `${count(n)} skipped (no longer ${plural(n, 'exists', 'exist')})`,
    skippedExisting: (n) => `${count(n)} skipped (already ${plural(n, 'exists', 'exist')}, not overwritten)`,
    failedKeys: (n) => `${count(n)} failed`,
    failedCommands: (n) => `${count(n)} failed`,
    treeHint: 'The key tree is a loaded snapshot; rescan to see newly imported keys',
  },
}

export default transfer

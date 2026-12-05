import type { Messages } from '../types'
import { count, plural } from '../helpers'

const shell: Messages['shell'] = {
  connectionFailed: (name) => `Failed to connect to ${name}`,
  openDbFirst: 'Open a database on the left first',
  notConnected: 'Not connected',

  titleBar: {
    commandPaletteSoon: 'The command palette is coming in a later version',
    commandPalette: 'Search commands, connections, and keys',
    settings: 'Settings',
    minimize: 'Minimize',
    restore: 'Restore',
    maximize: 'Maximize',
  },

  tabKind: {
    browser: 'Key browser',
    cli: 'CLI',
    monitor: 'Monitor',
    pubsub: 'Pub/Sub',
    memory: 'Memory analysis',
  },
  tab: {
    disconnected: 'Disconnected',
    close: 'Close tab',
    previewHint: 'Preview · double-click to keep open',
    keepOpen: 'Keep tab open',
    closeOthers: 'Close others',
    closeRight: 'Close to the right',
    closeAll: 'Close all',
  },
  newTab: {
    title: 'New tab',
    browser: 'Key browser',
    cli: 'CLI',
    monitor: 'Monitor',
    pubsub: 'Pub/Sub',
    memory: 'Memory analysis',
    import: 'Import…',
    importReadonly: "Can't import: this connection is read-only",
    scope: 'Scope for new tabs',
  },
  splitViewSoon: 'Split view is coming in a later version',

  idle: {
    hint: 'Select a connection on the left, or create a new one.',
    recent: 'Recent',
    noConnections: 'No connections yet',
    newConnection: 'New connection',
    connectFailed: 'Connection failed',
  },
  sessionClosed: {
    title: 'Connection closed',
    body: 'The session this tab belongs to has been disconnected.',
  },

  status: {
    cluster: 'Cluster',
    scanning: (n) => `Scanning… ${count(n)}`,
    keyCount: (n, complete) =>
      `${count(n)}${complete ? '' : '+'} ${complete ? plural(n, 'key', 'keys') : 'keys'}`,
    scanMore: 'Scan the next batch',
    runningTasks: (n) => `${count(n)} background ${plural(n, 'task', 'tasks')}`,
    stopTask: (label) => `Stop "${label}"`,
    stopTaskFailed: 'Failed to stop task',
    cloneTasks: 'Clone tasks',
    openMemoryBrowser: 'Open key browser sorted by memory',
    refreshMemory: 'Refresh memory usage',
  },
  taskType: {
    load_all_keys: 'Load all keys',
    search_keys: 'Search keys',
    batch_delete: 'Bulk delete',
    batch_ttl: 'Bulk set TTL',
    batch_delete_dry_run: 'Bulk delete (dry run)',
    batch_ttl_dry_run: 'Bulk set TTL (dry run)',
    memory_analysis: 'Memory analysis',
    monitor: 'Monitor',
    subscribe: 'Pub/Sub',
    psubscribe: 'Pub/Sub',
    import_keys: 'Import keys',
    import_commands: 'Import commands',
    export_keys: 'Export keys',
    clone_key: 'Clone key',
    bitcount: 'Bitmap count',
  },

  clone: {
    done: (target) => `Cloned to ${target}`,
    failed: (target) => `Clone to ${target}`,
  },
  taskFault: {
    searchFailed: 'Search task failed',
    prefixScanFailed: 'Prefix scan task failed',
    statusLost: 'Task status is no longer available',
  },

  selectAllLoaded: 'Select or deselect all loaded rows',
}

export default shell

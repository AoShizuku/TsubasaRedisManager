import type { Messages } from '../types'
import { count } from '../helpers'

const sidebar: Messages['sidebar'] = {
  connections: 'Connections',
  newConnection: 'New connection',
  reloadConnections: 'Reload connections',
  settings: 'Settings',
  modes: {
    tree: 'Tree',
    list: 'List',
  },
  compactPaths: 'Compact paths: merge single-child levels into one row',
  rescanDb: 'Rescan current database',
  search: {
    clearScope: 'Clear prefix scope',
    placeholderInPrefix: 'Search in this prefix',
    placeholderInDb: (db) => `Search keys in db${db}`,
    placeholderNoDb: 'Open a database first',
  },
  viewInBrowser: 'View in key browser',
  scanOptions: {
    title: 'Scan options',
    perBatch: 'per batch',
    treeNodeLimit: 'Tree node limit',
    indentGuides: 'Indent guides',
    treeTtl: 'Show TTL in tree',
    treeTtlCost: 'One extra TTL command per key, pipelined with TYPE',
    note: 'Changes take effect on the next scan.',
  },
  deleteKey: {
    readonly: "Can't delete: this connection is read-only",
    title: 'Delete key',
    body: "This can't be undone.",
    binaryDetail: (key) => `${key} (binary)`,
  },
  tags: {
    cluster: 'Cluster',
    sentinel: 'Sentinel',
  },
  menu: {
    collapse: 'Collapse',
    connectAndExpand: 'Connect and expand',
    editConnection: 'Edit connection…',
    disconnect: 'Disconnect',
    deleteConnection: 'Delete connection',
    newKey: 'New key…',
    openInBrowser: 'Open in key browser',
    cli: 'CLI',
    export: 'Export…',
    import: 'Import…',
    rescan: 'Rescan',
    closeDb: 'Close database',
    copyKeyName: 'Copy key name',
    copyBase64: 'Copy as base64',
    cloneKey: 'Clone key…',
    newKeyInPrefix: 'New key under this prefix…',
    searchHere: 'Search in this prefix',
    scanPrefix: 'Scan this prefix',
    exportPrefix: 'Export this prefix…',
    copyPrefix: 'Copy prefix',
    bulkSetTtl: 'Bulk set TTL…',
    bulkDelete: 'Bulk delete…',
  },
  readonlyHint: 'This connection is read-only',
  importReadonlyHint: "Can't import: this connection is read-only",
  scanPrefixBlocked: {
    searching: 'Search in progress; exit search first',
    scanning: 'This prefix is already being scanned',
    complete: 'This prefix is fully scanned',
  },
  partialCount: {
    clickable: 'Scan incomplete; there may be more keys. Click to scan this prefix.',
    static: 'Scan incomplete; there may be more keys',
  },
  exactMatch: 'Exact match',
  more: {
    scanning: 'Scanning…',
    treeLimit: (ratio) => `Tree node limit reached (${ratio}), load more`,
    loadMore: (ratio) => `Load more (${ratio} loaded)`,
  },
  searchStatus: {
    running: (found, progress) => `${count(found)} found · scanning…${progress === null ? '' : ` ${progress}`}`,
    limited: {
      // 句末是不间断空格：text 与 link 是相邻的两个 flex 项，普通空格在行尾会被吞掉
      text: (limit) => `Limit reached (${count(limit)}). Refine the pattern or `,
      link: 'view in key browser',
    },
    cancelled: (found) => `${count(found)} found · cancelled`,
    failed: (found) => `${count(found)} found · scan failed`,
  },
  hints: {
    connecting: 'Connecting…',
    noMatch: 'No matching keys',
    emptyDb: 'This database is empty',
  },
  toasts: {
    connectFailed: (name) => `Failed to connect to ${name}`,
    openDbFailed: (db) => `Failed to open db${db}`,
    openDatabaseFailed: 'Failed to open database',
    deleteConnectionBody:
      'The connection settings and the password saved in the system keychain will be deleted. Data on the server is not affected.',
    connectionDeleted: 'Connection deleted',
    deleteConnectionFailed: 'Failed to delete connection',
    copied: 'Copied',
  },
}

export default sidebar

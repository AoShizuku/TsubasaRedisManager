import type { Messages } from '../types'
import { count } from '../helpers'

const settings: Messages['settings'] = {
  title: 'Settings',
  sections: {
    general: 'General',
    appearance: 'Appearance',
    editor: 'Editor',
    security: 'Security',
    viewer: 'Data viewer',
    formatter: 'Formatter',
    shortcuts: 'Shortcuts',
    about: 'About',
  },

  general: {
    lead: 'Scanning and delete confirmation.',
    scanCountHint: 'Per-batch hint for scanning. Higher values mean fewer round trips but longer blocking per call.',
    taskScanCount: {
      label: 'Task SCAN COUNT',
      hint: 'Per-batch hint for tasks that scan to the end, such as search and prefix scans. Sparse matches come back small, so higher values save round trips.',
    },
    treeNodeLimit: {
      label: 'Tree node limit',
      hint: 'Once more keys than this are loaded, automatic scanning stops and "Load more" appears instead.',
    },
    confirmDelete: {
      label: 'Confirm before deleting',
      hint: 'When off, deleting keys and collection members no longer asks for confirmation.',
    },
    ttlSoon: {
      label: 'Expiring-soon threshold',
      hint: 'When the TTL drops below this many seconds, its tag turns amber.',
    },
    seconds: 'seconds',
  },

  appearance: {
    lead: 'Language, density, fonts, and zoom.',
    language: {
      label: 'Language',
      auto: (resolved) => `System (${resolved})`,
    },
    darkTheme: {
      label: 'Dark theme',
      hint: 'v0.1 only has the light theme.',
    },
    density: {
      label: 'Row density',
      hint: 'Sets the row height of the key tree and data tables.',
    },
    densities: {
      compact: 'Compact',
      standard: 'Standard',
      cozy: 'Cozy',
    },
    uiFont: {
      label: 'UI font',
      hint: 'For interface text such as buttons, menus, and descriptions.',
    },
    monoFont: {
      label: 'Monospace font',
      hint: 'For data such as key names, fields, values, and entry IDs.',
    },
    defaultFont: 'Default',
    zoom: {
      label: 'Zoom',
      current: (percent) => `Currently ${percent}%`,
    },
    keyTree: 'Key tree',
    defaultView: {
      label: 'Default view',
      hint: 'List mode drops the indentation and shows only key names and type dots.',
    },
    modes: {
      tree: 'Tree',
      list: 'List',
    },
    compactPaths: {
      label: 'Compact paths',
      hint: 'Merge single-child levels into one row, down to the first level with more than one child.',
    },
    indentGuides: {
      label: 'Indent guides',
      hint: 'Vertical lines that show nesting; most useful at depth 3 and beyond.',
    },
    treeTtl: {
      label: 'Show TTL tags',
      hint: 'One extra TTL command per key, pipelined with TYPE. Keys about to expire are marked amber.',
    },
  },

  editor: {
    lead: 'How the STRING value editor behaves.',
    wordWrap: {
      label: 'Word wrap',
      hint: 'Wrap long lines instead of scrolling horizontally.',
    },
    minimap: {
      label: 'Minimap',
      hint: 'The code overview on the right. Best turned off in narrow windows.',
    },
    tabSize: 'Indent width',
    formatJson: {
      label: 'Format JSON on open',
      hint: 'Indent values recognized as JSON. Nothing is written back to the server unless you save.',
    },
  },

  security: {
    lead: 'Credential storage and saved connections.',
    keychain:
      'Passwords, SSH passphrases, and Sentinel node passwords are stored in the system keychain; the connection settings file only records whether each one is saved.',
    rsaUnsupported:
      "RSA private keys aren't supported yet: the Rust crypto library we depend on has no fix for RUSTSEC-2023-0071. For SSH, use Ed25519 or ECDSA instead.",
    savedConnections: (n) => `Saved connections (${count(n)})`,
    passwordTag: 'Password',
  },

  viewer: {
    lead: 'Codec support for values.',
    columns: {
      codec: 'Codec',
      declared: 'Declared support',
      status: 'Status',
      detect: 'Auto-detect',
    },
    implemented: 'Available',
    notImplemented: 'Not implemented',
    detectable: 'Included',
    manualOnly: 'Manual only',
    note: "The four compression codecs decode and encode. Among the serialization formats, MessagePack and Protobuf have no reliable magic number — any bytes may be valid MessagePack — so they're left out of auto-detect and must be chosen manually. Python pickle and Java serialization are parsed purely as byte structures: no classes are loaded, no objects are instantiated, and no deserialization hooks run; for safety, they are never encoded back. Anything not implemented is grayed out and labeled, rather than failing only once you click it.",
  },

  formatter: {
    lead: 'Process values with an external program. The value is written to a temp file as hex and passed to it.',
    command: {
      label: 'Command',
      hint: 'Path to the executable.',
    },
    params: {
      label: 'Argument template',
      hint: 'Supports the {file} {key} {field} {score} {member} placeholders.',
    },
    timeout: 'Timeout',
    ms: 'ms',
    maxOutput: {
      label: 'Output limit',
      hint: 'Anything beyond this is truncated.',
    },
    bytes: 'bytes',
    batRejected:
      "On Windows, the backend rejects {code}.bat{/code} and {code}.cmd{/code} outright — their argument escaping rules are easy to abuse for command injection. This restriction can't be bypassed.",
    trial: 'Test run',
    sample: 'Sample',
    run: 'Run',
    noOutput: '(no output)',
    runFailed: 'Failed to run the formatter',
  },

  shortcuts: {
    lead: "Shortcuts are fixed in v0.1 and can't be customized yet.",
    columns: {
      action: 'Action',
      keys: 'Keys',
    },
    newKeyBrowser: 'New key browser',
    newCli: 'New CLI',
    closeTab: 'Close current tab',
    refresh: 'Refresh current view',
    treeNavigation: 'Navigate the tree',
    cliHistory: 'Command history',
    deleteWord: 'Delete previous word',
    clearScreen: 'Clear screen',
    notInInputs: ' (not in text fields)',
    inCli: ' (in CLI)',
  },

  about: {
    project: 'Project',
    homepage: 'Homepage',
    license: 'License',
    mitNotice: 'Copyright © 2026 AoShizuku. This software is provided "as is", without warranty of any kind.',
    thirdParty: {
      label: 'Third-party components',
      hint: 'The license and copyright notices of the components below are distributed with this program.',
    },
    viewLicenses: 'View full text',
    openLicensesFailed: 'Failed to open the third-party license file',
    codicon: {
      label: 'Codicon icon font',
      hint: '© Microsoft Corporation, licensed under CC BY 4.0, distributed with Monaco Editor.',
    },
    licenseTerms: 'License terms',
  },

  update: {
    heading: 'Updates and reset',
    endpoint: {
      label: 'Update check URL',
      hint: 'Leave blank to skip update checks.',
    },
    check: 'Check',
    checkFailed: 'Failed to check for updates',
    status: {
      available: (version) => `Version ${version} is available`,
      notAvailable: "You're up to date",
      notConfigured: 'No update URL configured',
      failed: 'Check failed',
    },
    currentVersion: (version) => `Current version ${version}`,
    view: 'View',
  },

  reset: {
    label: 'Reset settings',
    hint: "Only affects interface preferences; saved connections aren't touched.",
    button: 'Reset',
    confirmTitle: 'Reset all settings?',
    confirmBody: "All interface preferences go back to their defaults. Saved connections aren't affected.",
    confirm: 'Reset',
    done: 'Settings reset to defaults',
  },
}

export default settings

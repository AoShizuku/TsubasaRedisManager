import type { Messages } from '../types'

const connection: Messages['connection'] = {
  titleNew: 'New connection',
  titleEdit: 'Edit connection',
  keychainNote: 'Passwords and passphrases are stored in the system keychain, not in the config file',
  tab: {
    general: 'General',
    tls: 'TLS',
    ssh: 'SSH',
    sentinel: 'Sentinel',
    advanced: 'Advanced',
  },
  tabOn: 'On',

  name: 'Name',
  namePlaceholder: 'Leave blank to use host:port/db',
  host: 'Host',
  username: 'Username',
  usernamePlaceholder: 'Leave blank for Redis 5 and earlier',
  password: 'Password',
  savedSecretPlaceholder: 'Saved; leave blank to keep it',
  keychain: 'Keychain',
  keychainTitle: 'Stored in the system keychain',
  clearAuth: 'Remove the saved password from the keychain',
  db: 'Database',
  color: 'Color',
  noColor: 'None',
  readonly: 'Read-only',
  readonlyHint: 'Blocks all write commands. Recommended for production.',

  tls: {
    enable: 'Use TLS',
    ca: 'CA certificate',
    caPlaceholder: 'Path to ca.crt',
    cert: 'Client certificate',
    certPlaceholder: 'Path to client.crt',
    key: 'Client key',
    keyPlaceholder: 'Path to client.key',
    servername: 'SNI hostname',
    servernamePlaceholder: 'Only if the certificate hostname differs from the host',
    insecure: 'Skip verification',
    insecureWarning:
      'With certificate verification off, the connection is open to man-in-the-middle attacks. Use it only in test environments with self-signed certificates.',
  },

  ssh: {
    enable: 'Use SSH tunnel',
    host: 'SSH host',
    privateKey: 'Private key',
    passphrase: 'Passphrase',
    timeout: 'Timeout',
    seconds: 'seconds',
    rsaUnsupported:
      "RSA private keys aren't supported yet: the Rust crypto library we depend on has no fix for RUSTSEC-2023-0071. Use an Ed25519 or ECDSA key instead.",
  },

  sentinel: {
    enable: 'Use Sentinel',
    clusterOn: 'Cluster mode is on',
    nodePassword: 'Node password',
    nodePasswordPlaceholder: 'Only if it differs from the Sentinel password',
    hint: 'The host and password under "General" connect to Sentinel itself; this password is for the data nodes it manages.',
  },

  advanced: {
    cluster: 'Cluster mode',
    sentinelOn: 'Sentinel is on',
    separator: 'Separator',
    separatorHint: 'How the key tree groups keys into levels; leave blank for a flat list',
    conflict: "Cluster and Sentinel can't both be on — the backend rejects this combination when it plans the connection.",
  },

  test: 'Test connection',
  testOk: (name) => `Connected to ${name}`,
  testFailed: 'Connection test failed',
  loadFailed: 'Failed to load connection settings',
  savedReconnect: 'Settings updated and the connection was closed; please reconnect',
  savedUnsavedSecrets:
    'Connection settings saved, but the system keychain is unavailable so passwords won\'t be saved; right-click the connection and choose "Connect with credentials…" when needed',
  savedUnsavedSecretsReconnect:
    'Connection settings saved, but the system keychain is unavailable so passwords won\'t be saved; the connection was closed and needs to be reconnected (use "Connect with credentials…" if a password is required)',
  updated: 'Connection updated',
  saved: 'Connection saved',

  transient: {
    title: 'Enter temporary credentials',
    note: 'For this run only — kept in memory and not saved to disk; cleared on restart or when you edit or delete this connection. Blank fields are left untouched and still read from the keychain when available.',
    missing: 'Missing',
    connect: 'Connect',
    fields: {
      redisAuth: 'Connection password',
      sshPassword: 'SSH password',
      sshPassphrase: 'SSH passphrase',
      sentinelNodePassword: 'Sentinel node password',
    },
  },

  issue: {
    hostRequired: 'Redis host is required',
    clusterWithSentinel: "Cluster and Sentinel can't both be on",
    masterNameRequired: 'Sentinel master name is required',
    sshHostAndUser: 'SSH host and username are required',
    sshSecret: 'SSH needs a password or a private key',
  },
}

export default connection

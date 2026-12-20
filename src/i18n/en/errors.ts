import type { Messages } from '../types'
import type {
  CliRejectionRule,
  ErrorArgsByCode,
  JsonInvalidReason,
  KeychainBackend,
  SecretField,
  StreamBatchOperation,
} from '@/types/ipc'
import { count, plural } from '../helpers'
import capabilities from './capabilities'

/** A key name inside an error sentence: control characters become `\uXXXX` so newlines and tabs don't break the sentence. */
function visibleName(name: string): string {
  return name.replace(/[\u0000-\u001f\u007f]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`)
}

/** The JSON text to write failed validation. Positions are 1-based and omitted when unknown. */
function jsonInvalid(reason: JsonInvalidReason, line?: number, column?: number, name?: string): string {
  const at = line !== undefined && column !== undefined ? ` (line ${count(line)}, column ${count(column)})` : ''
  switch (reason) {
    case 'duplicateKey':
      return `Duplicate key "${visibleName(name ?? '')}"${at}; servers keep different copies of it, so remove the duplicate first`
    case 'notUtf8':
      return "The string isn't valid UTF-8, so a JSON string can't hold it"
    case 'syntax':
    default:
      return `Not a single valid JSON value${at}`
  }
}

function seconds(n: number): string {
  return `${count(n)} ${plural(n, 'second', 'seconds')}`
}

function cliRejected(command: string, rule: CliRejectionRule, limitSecs: number | undefined): string {
  const blocked = `\`${command}\` was blocked`
  const limit = seconds(limitSecs ?? 0)
  switch (rule) {
    case 'dbSwitch':
      return `${blocked}: it would switch the database for the whole session, and open tabs would read and write the other database. To switch databases, expand that DB in the sidebar`
    case 'transaction':
      return `${blocked}: it would queue every later command in this session into a transaction, so saves in tabs would report success without running. For atomic execution, write a single EVAL script`
    case 'pubSub':
      return `${blocked}: it would put the whole session into subscribe mode, and the server would reject everything else. To subscribe, open "Pub/Sub" from the "+" on the tab bar`
    case 'monitor':
      return `${blocked}: it would turn the whole session into a monitor stream, and the server would reject everything else. To monitor, open "Monitor" from the "+" on the tab bar`
    case 'replication':
      return `${blocked}: it would turn the session's connection into a replication stream`
    case 'quit':
      return `${blocked}: it would close the connection the whole session shares, and operations in progress would fail. To disconnect, use the sidebar`
    case 'clientReply':
      return `${blocked}: the server would stop replying to this session in order, and every later operation would time out`
    case 'protocol':
      return `${blocked}: it would switch the whole session to another protocol version, and some values would be read incorrectly`
    case 'auth':
      return `${blocked}: it would switch the whole session to another user, and a reconnect would silently switch back to the original one. To change users, edit the connection`
    case 'unboundedBlock':
      return `${blocked}: its blocking timeout is 0 (wait forever) or longer than ${limit}. Use a timeout of at most ${limit}`
    case 'sessionWait':
      return `${blocked}: it waits on the session's own connection, so everything else queues behind it. The timeout must be between 1 millisecond and ${limit}`
    default:
      return `${blocked}: it would affect the whole session`
  }
}

type ExecutableNotFound = ErrorArgsByCode['formatter.executable_not_found']

/** The formatter command wasn't found: one whole sentence per lookup and platform. The detail (the command) follows it. */
function executableNotFound(lookup: ExecutableNotFound['lookup'], platform: ExecutableNotFound['platform']): string {
  if (lookup === 'file') return "The formatter executable couldn't be found"
  switch (platform) {
    case 'macos':
      return "Graphical apps don't get your terminal's PATH: when started from the Dock or Finder, commands that run in your terminal may not be found here (/opt/homebrew/bin and /usr/local/bin are searched too). Use the executable's absolute path instead. The formatter command couldn't be found on PATH"
    case 'linux':
      return "Graphical apps don't get your terminal's PATH, and directories like ~/.local/bin are often missing from it, so commands that run in your terminal may not be found here. Use the executable's absolute path instead. The formatter command couldn't be found on PATH"
    case 'windows':
    default:
      return "The formatter command couldn't be found on PATH"
  }
}

function tooManyIds(operation: StreamBatchOperation, max: number, received: number): string {
  const tail = `${count(max)} entries at a time, got ${count(received)}`
  switch (operation) {
    case 'ack':
      return `You can acknowledge at most ${tail}`
    case 'claim':
      return `You can claim at most ${tail}`
    case 'nack':
      return `You can release at most ${tail}`
    case 'ackDelete':
      return `You can acknowledge and delete at most ${tail}`
    case 'delete':
    default:
      return `You can delete at most ${tail}`
  }
}

function entries(n: number): string {
  return `${count(n)} ${plural(n, 'entry', 'entries')}`
}

function secretUnavailable(backend: KeychainBackend): string {
  switch (backend) {
    case 'windows':
      return 'Windows Credential Manager is unavailable'
    case 'macos':
      return 'macOS Keychain is unavailable'
    case 'secret-service':
      return 'The system Secret Service is unavailable (requires gnome-keyring or KWallet)'
    default:
      return 'The system keychain is unavailable'
  }
}

function secretMissing(field: SecretField): string {
  switch (field) {
    case 'redisAuth':
      return "The saved connection password wasn't found in the system keychain; edit the connection settings to enter it again"
    case 'sshPassword':
      return "The saved SSH password wasn't found in the system keychain; edit the connection settings to enter it again"
    case 'sshPassphrase':
      return "The saved SSH private key passphrase wasn't found in the system keychain; edit the connection settings to enter it again"
    case 'sentinelNodePassword':
      return "The saved Sentinel node password wasn't found in the system keychain; edit the connection settings to enter it again"
    default:
      return "The saved connection credentials weren't found in the system keychain; edit the connection settings to enter them again"
  }
}

const errors: Messages['errors'] = {
  'redis.connection_config_invalid': 'Invalid connection settings',
  'redis.connection_failed': 'Connection failed',
  'redis.tls_failed': 'TLS connection failed',
  'redis.cluster_failed': 'Cluster connection failed',
  'redis.sentinel_failed': 'Sentinel connection failed',
  'redis.command_failed': 'Redis command failed',
  'redis.permission_denied': ({ command }) =>
    command
      ? `The current user isn't allowed to run \`${command}\``
      : "The current user isn't allowed to run a command called by the script",
  'redis.capability_unsupported': (args) => {
    const name = capabilities.label[args.capability]
    return 'kind' in args ? capabilities.reason(name, args, false) : capabilities.notExecuted(name)
  },
  'redis.connection_not_found': 'The connection is closed',
  'redis.readonly_write_rejected': "Write commands aren't allowed in a read-only session",
  'redis.cli_command_rejected': ({ command, rule, limitSecs }) => cliRejected(command, rule, limitSecs),
  'redis.invalid_command': 'Invalid command',
  'redis.invalid_key': 'Invalid key',
  'native.failed': 'System operation failed',
  'redis.task_not_found': 'Task not found',
  'redis.task_cancelled': 'Task cancelled',
  'redis.task_failed': 'Task failed',
  'redis.task_invalid_request': 'Invalid task parameters',

  'config.host_required': 'Enter a host',
  'config.cluster_with_sentinel': "Cluster and Sentinel can't both be on",
  'config.sentinel_master_required': 'Enter the Sentinel master name',
  'config.ssh_host_required': 'Enter the SSH host and username',
  'config.ssh_auth_required': 'Enter an SSH password or private key',
  'config.tls_key_pair': 'The TLS client certificate and key must be set together',
  'tls.file_unreadable': ({ file, path }) =>
    file === 'ca'
      ? `Failed to read the TLS CA certificate file ${path}`
      : file === 'cert'
        ? `Failed to read the TLS client certificate file ${path}`
        : `Failed to read the TLS client key file ${path}`,
  'ssh.connect_timeout': ({ host, port, seconds: n }) =>
    `Timed out connecting to SSH server ${host}:${port} after ${seconds(n)}`,
  'ssh.connect_failed': ({ host, port }) => `Failed to connect to SSH server ${host}:${port}`,
  'ssh.auth_timeout': ({ method, seconds: n }) =>
    method === 'password'
      ? `SSH password authentication timed out after ${seconds(n)}`
      : `SSH public key authentication timed out after ${seconds(n)}`,
  'ssh.auth_failed': ({ method }) =>
    method === 'password' ? 'SSH password authentication failed' : 'SSH public key authentication failed',
  'ssh.key_unreadable': ({ path }) => `Failed to read the SSH private key ${path}`,
  'ssh.auth_rejected': 'The SSH server rejected the authentication',
  'ssh.listener_failed': 'Failed to open a local port for the SSH tunnel',
  'cluster.invalid_node_address': ({ address }) => `Invalid cluster node address: ${address}`,
  'cluster.no_healthy_masters': "The cluster has no healthy master, so it can't be reached over SSH",
  'sentinel.master_not_returned': "Sentinel didn't return a master address; check the master name",
  'redis.dedicated_cluster_unsupported': 'Not available on cluster connections: this needs a dedicated connection',
  'redis.dedicated_servername_unsupported':
    'Not available on connections with a TLS server name: this needs a dedicated connection',

  'ttl.relative_too_short': 'The TTL must be at least 1 second',
  'ttl.absolute_in_past': 'The expiry time must be in the future',
  'ttl.field_too_far': "A field's expiry time can't be later than the year 9999",
  'key.name_empty': "The new key name can't be empty",

  'import.csv_column_count': "The line doesn't have 3 columns (key, payload, TTL)",
  'import.csv_invalid_key': "The key column isn't valid hex",
  'import.csv_invalid_payload': "The payload column isn't valid hex",
  'import.csv_invalid_ttl': "The TTL column isn't a valid number of milliseconds",

  'redis.key_exists': 'The target key already exists; use another name',
  'redis.key_source_missing': 'The source key no longer exists',
  'redis.key_source_expired': 'The source key has expired; no copy was made',
  'redis.key_invalid_expiry': 'Invalid TTL',
  'redis.key_expiry_in_past': "The expiry time must be later than the server's current time",
  'redis.key_too_large': ({ limitMib }) =>
    `A single key can be cloned up to ${count(limitMib)} MiB; export larger keys instead`,
  'redis.key_initial_too_large': ({ limitMib }) => `The initial content is limited to ${count(limitMib)} MiB`,
  'redis.key_invalid_base64': 'Invalid Base64 content',
  'redis.key_row_count': ({ max }) => `The initial content needs 1 to ${count(max)} rows`,
  'redis.key_duplicate_field': 'Duplicate field in the initial content',
  'redis.key_duplicate_member': 'Duplicate member in the initial content',
  'redis.key_invalid_score': 'The score must be a number',
  'redis.key_score_nan': "The score can't be NaN",
  'redis.key_read_timeout': "Timed out while reading or preparing; the target wasn't written",
  'redis.key_unavailable': 'The transfer queue is closed',
  'redis.key_unsupported': "The target server doesn't support RESTORE, so the key can't be cloned as is",
  'redis.key_outcome_unknown': 'The target write timed out and its result is unknown; check the target key',
  'redis.key_outcome_interrupted':
    'The target write was interrupted or timed out and its result is unknown; check the target key',
  'redis.key_incompatible':
    "The target can't restore this serialization format (nothing was converted lossily); check its Redis version or required modules",
  'redis.key_invalid_target': 'The source and target keys are the same',
  'redis.clone_committing': 'Writing to the target has started; wait for the server to confirm the result',

  'redis.string_keep_ttl_unavailable':
    "Can't save without clearing the TTL: the server supports neither KEEPTTL nor Lua scripts",
  'redis.hash_ttl_write_unavailable':
    "Can't write the field and its TTL atomically: the server supports neither HSETEX nor Lua scripts",
  'redis.hash_keep_ttl_unavailable':
    "Can't save without clearing the field TTL: the server supports neither HSETEX nor Lua scripts",
  'redis.hash_rename_unavailable': "Can't rename without clearing the field TTL: Lua scripts are unavailable",

  'redis.stream_invalid_count': ({ what, max, count: received }) =>
    what === 'autoclaim'
      ? `The number of entries to claim must be between 1 and ${count(max)}, got ${count(received)}`
      : `The number of pending entries per read must be between 1 and ${count(max)}, got ${count(received)}`,
  'redis.stream_invalid_id': ({ form, id }) => {
    switch (form) {
      case 'add':
        return `The ID must be * or a full <ms>-<seq> (such as 1700000000000-0), got "${id}"`
      case 'groupPosition':
        return `The position must be $, 0, or a full <ms>-<seq> (such as 1700000000000-0), got "${id}"`
      case 'autoclaimStart':
        return `The start must be a full <ms>-<seq> (0-0 scans from the beginning), got "${id}"`
      case 'entry':
      default:
        return `"${id}" isn't a full entry ID (<ms>-<seq>)`
    }
  },
  'redis.stream_invalid_fields': ({ max }) => `An entry needs 1 to ${count(max)} fields`,
  'redis.stream_too_large': ({ limitMib }) => `An entry is limited to ${count(limitMib)} MiB`,
  'redis.stream_id_too_small':
    'The ID must be greater than the largest ID this stream has ever generated, deleted entries included, so it may need to be larger than any ID in the table; use * to let the server generate one',
  'redis.stream_id_zero': 'The ID must be greater than 0-0',
  'redis.stream_too_many_ids': ({ operation, max, count: received }) => tooManyIds(operation, max, received),
  'redis.stream_invalid_threshold': ({ strategy, threshold }) =>
    strategy === 'minId'
      ? `The ID must be <ms> or <ms>-<seq>, got "${threshold}"`
      : `The number of entries to keep must be a non-negative integer, got "${threshold}"`,
  'redis.stream_invalid_consumer': "The target consumer name can't be empty",
  'redis.stream_invalid_group': "The consumer group name can't be empty",
  'redis.stream_no_group': "The consumer group doesn't exist; it may have been deleted",
  'redis.stream_group_exists': 'A consumer group with this name already exists',
  'redis.stream_key_missing': 'This stream no longer exists',
  'redis.stream_delete_partial': ({ deleted }) =>
    `Delete stopped partway: ${entries(deleted)} confirmed deleted. Reload and delete the rest (deleting again is safe)`,
  'redis.stream_ack_partial': ({ acked }) =>
    `Acknowledge stopped partway: ${entries(acked)} confirmed acknowledged. Reload and acknowledge the rest (acknowledging again is safe)`,
  'redis.stream_claim_partial': ({ claimed }) =>
    `Claim stopped partway: ${entries(claimed)} confirmed claimed. Reload and claim the rest`,
  'redis.stream_autoclaim_partial': ({ claimed, cleaned }) =>
    cleaned > 0
      ? `Auto-claim stopped partway: ${entries(claimed)} confirmed claimed and ${count(cleaned)} dangling ${plural(cleaned, 'reference', 'references')} cleaned up. Reload and claim the rest (running it again is safe and doesn't increase the delivery count)`
      : `Auto-claim stopped partway: ${entries(claimed)} confirmed claimed. Reload and claim the rest (running it again is safe and doesn't increase the delivery count)`,
  'redis.stream_nack_partial': ({ released }) =>
    `Release stopped partway: ${entries(released)} confirmed released. Reload and release the rest (released entries have no owner; don't select them again)`,
  'redis.stream_nack_outcome_unknown':
    'The release result is unknown: the request timed out or the connection dropped, so these entries may already be released. Reload and check whether their owner is empty before deciding (releasing again isn\'t harmless: "not counted as a failure" (SILENT) lowers the delivery count every time)',
  'redis.stream_ack_delete_partial': ({ processed, deleted }) =>
    `Acknowledge and delete stopped partway: ${entries(processed)} confirmed processed (${count(deleted)} deleted). Reload and acknowledge and delete the rest (running it again is safe)`,
  'redis.stream_delete_ex_partial': ({ processed, deleted }) =>
    `Delete stopped partway: ${entries(processed)} confirmed processed (${count(deleted)} deleted). Reload and delete the rest (running it again is safe)`,
  'redis.stream_entry_missing': 'The entry no longer exists: it was deleted or trimmed',
  'redis.stream_field_missing':
    'The entry no longer has a field at this position: this ID now holds different content (the key may have been deleted and recreated with explicit IDs)',
  'redis.stream_field_mismatch':
    'The field at this position has a different name: this ID now holds different content (the key may have been deleted and recreated with explicit IDs)',

  'redis.json_key_changed': 'This key no longer exists or is no longer JSON',
  'redis.json_path_missing': 'This node no longer exists; it may have just been deleted or changed elsewhere',
  'redis.json_node_changed': 'This node is now a different type; it may have just been changed elsewhere',
  'redis.json_path_unaddressable': 'The server cannot address this field name by path',
  'redis.json_keys_too_large': ({ limitMib }) =>
    `The field list exceeds ${count(limitMib)} MiB and cannot be listed. Open fields by name instead`,
  'redis.json_path_exists': 'A field with this name already exists; nothing was overwritten',
  'redis.json_text_too_large': ({ limitMib }) =>
    `The text exceeds ${count(limitMib)} MiB and can't be opened as text; browse it in the tree instead`,
  'redis.json_invalid': ({ reason, line, column, name }) => jsonInvalid(reason, line, column, name),
  'redis.json_not_written': "The server didn't write the value, and the reason couldn't be determined",
  'redis.json_root_write_unavailable':
    "Lua scripts aren't available, so the whole document can't be written back without clearing the TTL; edit individual nodes in the tree instead",

  'formatter.command_missing': 'No formatter command is set',
  'formatter.command_not_path': 'Without shell execution, the formatter command must be the path to an executable',
  'formatter.shell_not_found': "The system shell couldn't be found",
  'formatter.executable_not_found': ({ lookup, platform }) => executableNotFound(lookup, platform),
  'formatter.batch_needs_shell': 'Windows batch files need shell execution',
  'formatter.invalid_value': "The value to format isn't valid Base64",
  'formatter.template_invalid': "The formatter argument template couldn't be parsed",
  'formatter.io_failed': 'Formatter I/O failed',
  'formatter.spawn_failed': 'Failed to start the formatter command',
  'formatter.working_dir_invalid': 'The formatter working directory is invalid',

  'codec.unsupported': "The backend doesn't support this codec",
  'codec.encode_failed': 'Encode failed',
  'codec.decode_failed': 'Decode failed',
  'codec.payload_too_large': 'The content is too large to encode or decode',

  'connection_store.not_found': 'Connection not found',
  'connection_store.load_failed': 'Failed to load connection settings',
  'connection_store.save_failed': 'Failed to save connection settings',
  'connection_store.secret_unavailable': ({ backend }) => secretUnavailable(backend),
  'connection_store.secret_missing': ({ field }) => secretMissing(field),
  'connection_store.secret_read_failed': 'Failed to read the connection credentials',
  'connection_store.secret_write_failed': 'Failed to save the connection credentials',
  'connection_store.secret_delete_failed': 'Failed to delete the connection credentials',
}

export default errors

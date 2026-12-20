/**
 * 后端错误：按 `AppErrorPayload.code` 出句子，`args` 填空（`api/invoke.ts` 的 `AppFault`）。
 * 条目与 `src/types/ipc.ts` 的 `ErrorArgsByCode` 一一对应：少一个 code、参数对不上都编译不过。
 * `detail`（服务端与库的原文）不在这里，由 `AppFault.text` 接在句子后面。
 */
import type {
  CliRejectionRule,
  ErrorArgsByCode,
  ErrorCode,
  JsonInvalidReason,
  KeychainBackend,
  SecretField,
  StreamBatchOperation,
} from '@/types/ipc'
import { count } from '../helpers'
import capabilities from './capabilities'

/** 没有参数的 code 是一句话，有参数的是函数。 */
export type ErrorEntries = {
  readonly [C in ErrorCode]: ErrorArgsByCode[C] extends null ? string : (args: ErrorArgsByCode[C]) => string
}

/** 错误句子里的键名：控制字符写成 `\uXXXX`，免得换行、制表符把句子撑断。 */
function visibleName(name: string): string {
  return name.replace(/[\u0000-\u001f\u007f]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`)
}

/** 写入的 JSON 文本没通过校验。位置从 1 起，缺了就不写。 */
function jsonInvalid(reason: JsonInvalidReason, line?: number, column?: number, name?: string): string {
  const at = line !== undefined && column !== undefined ? `（第 ${count(line)} 行第 ${count(column)} 列）` : ''
  switch (reason) {
    case 'duplicateKey':
      return `键「${visibleName(name ?? '')}」重复${at}：各服务端保留的是不同的那一个，请先去掉重复`
    case 'notUtf8':
      return '字符串内容不是有效的 UTF-8，JSON 字符串存不下'
    case 'syntax':
    default:
      return `不是单个有效的 JSON 值${at}`
  }
}

/** CLI 拦下一条命令的理由：会波及同一会话上的其他流量。见 doc/backend/sessions.md「CLI 不能改会话的连接状态」。 */
function cliRejected(command: string, rule: CliRejectionRule, limitSecs: number | undefined): string {
  const cmd = `\`${command}\``
  const limit = count(limitSecs ?? 0)
  switch (rule) {
    case 'dbSwitch':
      return `${cmd} 会让整个会话换库，已打开的标签页会跟着读写别的库，已拦下。切库请在侧栏展开对应 DB`
    case 'transaction':
      return `${cmd} 会把这个会话之后的命令全部排进事务队列，标签页里的保存会报成功却没有执行，已拦下。需要原子执行请写成一条 EVAL 脚本`
    case 'pubSub':
      return `${cmd} 会让整个会话进入订阅模式，其他操作全部被服务端拒绝，已拦下。订阅请从标签栏的「+」打开「订阅 (Pub/Sub)」`
    case 'monitor':
      return `${cmd} 会让整个会话变成监视流，其他操作全部被服务端拒绝，已拦下。监视请从标签栏的「+」打开「Monitor」`
    case 'replication':
      return `${cmd} 会把整个会话的连接变成复制流，已拦下`
    case 'quit':
      return `${cmd} 会断开整个会话共用的连接，正在进行的操作会失败，已拦下。断开请在侧栏操作`
    case 'clientReply':
      return `${cmd} 会让服务端不再按序回复这个会话，之后的操作全部超时，已拦下`
    case 'protocol':
      return `${cmd} 会把整个会话切换到别的协议版本，部分读数会被读错，已拦下`
    case 'auth':
      return `${cmd} 会把整个会话换成另一个用户，而断线重连后又会悄悄换回原来的用户，已拦下。换用户请编辑连接配置`
    case 'unboundedBlock':
      return `${cmd} 的阻塞超时为 0（无限等待）或超过 ${limit} 秒，已拦下。请给一个不超过 ${limit} 秒的超时`
    case 'sessionWait':
      return `${cmd} 要在会话自己的连接上等待，期间其他操作都会排队，超时须在 1 毫秒到 ${limit} 秒之间，已拦下`
    default:
      return `${cmd} 会影响整个会话，已拦下`
  }
}

type ExecutableNotFound = ErrorArgsByCode['formatter.executable_not_found']

/** 找不到格式化命令：按查找方式与平台各出一整句。句子后面接着 detail（填的命令）。 */
function executableNotFound(lookup: ExecutableNotFound['lookup'], platform: ExecutableNotFound['platform']): string {
  if (lookup === 'file') return '找不到格式化命令的可执行文件'
  switch (platform) {
    case 'macos':
      return '图形应用的 PATH 与终端里的不同，从程序坞或访达启动时，终端里能运行的命令这里不一定找得到（已另外查找 /opt/homebrew/bin 与 /usr/local/bin），请改填可执行文件的绝对路径。在 PATH 里找不到格式化命令'
    case 'linux':
      return '图形应用的 PATH 与终端里的不同，~/.local/bin 这类目录常常不在其中，终端里能运行的命令这里不一定找得到，请改填可执行文件的绝对路径。在 PATH 里找不到格式化命令'
    case 'windows':
    default:
      return '在 PATH 里找不到格式化命令'
  }
}

/** 一次带太多 ID：每种操作一整句。 */
function tooManyIds(operation: StreamBatchOperation, max: number, received: number): string {
  const tail = `${count(max)} 条消息，收到 ${count(received)} 条`
  switch (operation) {
    case 'ack':
      return `一次最多确认 ${tail}`
    case 'claim':
      return `一次最多认领 ${tail}`
    case 'nack':
      return `一次最多释放 ${tail}`
    case 'ackDelete':
      return `一次最多确认并删除 ${tail}`
    case 'delete':
    default:
      return `一次最多删除 ${tail}`
  }
}

/** 系统密钥链不可用：按后端实现各出一整句。 */
function secretUnavailable(backend: KeychainBackend): string {
  switch (backend) {
    case 'windows':
      return 'Windows 凭据管理器不可用，无法读写连接密码'
    case 'macos':
      return 'macOS 钥匙串不可用，无法读写连接密码'
    case 'secret-service':
      return '系统密钥服务不可用（需要运行 gnome-keyring 或 KWallet），无法读写连接密码'
    default:
      return '系统密钥链不可用，无法读写连接密码'
  }
}

/** 系统密钥链里找不到已保存的凭据：按字段各出一整句。 */
function secretMissing(field: SecretField): string {
  switch (field) {
    case 'redisAuth':
      return '已保存的连接密码在系统密钥链里找不到了，请编辑连接配置重新填写'
    case 'sshPassword':
      return '已保存的 SSH 密码在系统密钥链里找不到了，请编辑连接配置重新填写'
    case 'sshPassphrase':
      return '已保存的 SSH 私钥口令在系统密钥链里找不到了，请编辑连接配置重新填写'
    case 'sentinelNodePassword':
      return '已保存的哨兵节点密码在系统密钥链里找不到了，请编辑连接配置重新填写'
    default:
      return '已保存的连接凭据在系统密钥链里找不到了，请编辑连接配置重新填写'
  }
}

export default {
  /* 连接与命令 */
  'redis.connection_config_invalid': '连接配置无效',
  'redis.connection_failed': '连接失败',
  'redis.tls_failed': 'TLS 连接失败',
  'redis.cluster_failed': '集群连接失败',
  'redis.sentinel_failed': '哨兵连接失败',
  'redis.command_failed': 'Redis 命令执行失败',
  'redis.permission_denied': ({ command }) =>
    command ? `当前用户无权执行 \`${command}\`` : '当前用户无权执行脚本里调用的命令',
  'redis.capability_unsupported': (args) => {
    const name = capabilities.label[args.capability]
    return 'kind' in args ? capabilities.reason(name, args, false) : capabilities.notExecuted(name)
  },
  'redis.connection_not_found': '连接已关闭',
  'redis.readonly_write_rejected': '只读会话不能执行写命令',
  'redis.cli_command_rejected': ({ command, rule, limitSecs }) => cliRejected(command, rule, limitSecs),
  'redis.invalid_command': '命令无效',
  'redis.invalid_key': 'Key 无效',
  'native.failed': '系统操作失败',
  'redis.task_not_found': '任务不存在',
  'redis.task_cancelled': '任务已取消',
  'redis.task_failed': '任务失败',
  'redis.task_invalid_request': '任务参数无效',

  /* 连接配置 */
  'config.host_required': '请填写主机地址',
  'config.cluster_with_sentinel': '集群与哨兵不能同时启用',
  'config.sentinel_master_required': '请填写哨兵的主节点名',
  'config.ssh_host_required': '请填写 SSH 主机与用户名',
  'config.ssh_auth_required': '请填写 SSH 密码或私钥',
  'config.tls_key_pair': 'TLS 客户端证书与私钥必须同时配置',
  'tls.file_unreadable': ({ file, path }) =>
    file === 'ca'
      ? `无法读取 TLS CA 证书文件 ${path}`
      : file === 'cert'
        ? `无法读取 TLS 客户端证书文件 ${path}`
        : `无法读取 TLS 客户端私钥文件 ${path}`,
  'ssh.connect_timeout': ({ host, port, seconds }) => `连接 SSH 服务器 ${host}:${port} 超时（${count(seconds)} 秒）`,
  'ssh.connect_failed': ({ host, port }) => `连接 SSH 服务器 ${host}:${port} 失败`,
  'ssh.auth_timeout': ({ method, seconds }) =>
    method === 'password' ? `SSH 密码认证超时（${count(seconds)} 秒）` : `SSH 公钥认证超时（${count(seconds)} 秒）`,
  'ssh.auth_failed': ({ method }) => (method === 'password' ? 'SSH 密码认证失败' : 'SSH 公钥认证失败'),
  'ssh.key_unreadable': ({ path }) => `无法读取 SSH 私钥 ${path}`,
  'ssh.auth_rejected': 'SSH 服务器拒绝了认证',
  'ssh.listener_failed': 'SSH 隧道无法在本机监听端口',
  'cluster.invalid_node_address': ({ address }) => `集群节点地址无效：${address}`,
  'cluster.no_healthy_masters': '集群里没有可用的主节点，无法经 SSH 连接',
  'sentinel.master_not_returned': '哨兵没有返回主节点地址，请检查主节点名',
  'redis.dedicated_cluster_unsupported': '集群连接不支持这项操作：它需要一条独立的连接',
  'redis.dedicated_servername_unsupported': '设置了 TLS 服务器名称的连接不支持这项操作：它需要一条独立的连接',

  /* TTL 与 key 名 */
  'ttl.relative_too_short': '过期时间至少为 1 秒',
  'ttl.absolute_in_past': '到期时间必须晚于当前时间',
  'ttl.field_too_far': '字段的到期时间不能晚于 9999 年',
  'key.name_empty': '新的 Key 名不能为空',

  /* 导入的行格式 */
  'import.csv_column_count': '这一行不是 3 列（key、payload、TTL）',
  'import.csv_invalid_key': 'key 列不是有效的十六进制',
  'import.csv_invalid_payload': 'payload 列不是有效的十六进制',
  'import.csv_invalid_ttl': 'TTL 列不是有效的毫秒数',

  /* 新建与克隆 */
  'redis.key_exists': '目标 Key 已存在，请使用其他名称',
  'redis.key_source_missing': '源 Key 已不存在',
  'redis.key_source_expired': '源 Key 的过期时间已到，未创建副本',
  'redis.key_invalid_expiry': '过期时间无效',
  'redis.key_expiry_in_past': '过期时间必须晚于服务器当前时间',
  'redis.key_too_large': ({ limitMib }) => `单 Key 克隆上限为 ${count(limitMib)} MiB，请使用导出流程处理更大的 Key`,
  'redis.key_initial_too_large': ({ limitMib }) => `初始内容上限为 ${count(limitMib)} MiB`,
  'redis.key_invalid_base64': 'Base64 内容无效',
  'redis.key_row_count': ({ max }) => `初始内容需要 1 至 ${count(max)} 行`,
  'redis.key_duplicate_field': '初始字段重复',
  'redis.key_duplicate_member': '初始成员重复',
  'redis.key_invalid_score': 'score 必须是数字',
  'redis.key_score_nan': 'score 不能是 NaN',
  'redis.key_read_timeout': '读取或准备阶段超时，目标尚未写入',
  'redis.key_unavailable': '传输队列已关闭',
  'redis.key_unsupported': '目标服务器不支持 RESTORE，无法原样克隆',
  'redis.key_outcome_unknown': '目标写入响应超时，结果待确认；请检查目标 Key',
  'redis.key_outcome_interrupted': '目标写入连接中断或超时，结果待确认；请检查目标 Key',
  'redis.key_incompatible': '目标无法恢复该序列化格式，请检查 Redis 版本或所需模块；未进行有损转换',
  'redis.key_invalid_target': '源 Key 与目标 Key 相同',
  'redis.clone_committing': '目标写入已开始，需等待服务器确认结果',

  /* 保留 TTL 的写法都走不通（cause 说 Lua 脚本为什么不可用） */
  'redis.string_keep_ttl_unavailable': '服务端不支持 KEEPTTL，Lua 脚本也不可用，无法在保留过期时间的前提下保存',
  'redis.hash_ttl_write_unavailable': '服务端不支持 HSETEX，Lua 脚本也不可用，无法把字段值与过期时间一起原子写入',
  'redis.hash_keep_ttl_unavailable': '服务端不支持 HSETEX，Lua 脚本也不可用，无法在保留字段过期时间的前提下保存',
  'redis.hash_rename_unavailable': 'Lua 脚本不可用，无法在保留字段过期时间的前提下改名',

  /* Stream */
  'redis.stream_invalid_count': ({ what, max, count: received }) =>
    what === 'autoclaim'
      ? `一次认领的条数必须在 1 至 ${count(max)} 之间，收到 ${count(received)}`
      : `每次读取的待确认消息数必须在 1 至 ${count(max)} 之间，收到 ${count(received)}`,
  'redis.stream_invalid_id': ({ form, id }) => {
    switch (form) {
      case 'add':
        return `ID 必须是 * 或完整的 <毫秒>-<序号>（如 1700000000000-0），收到「${id}」`
      case 'groupPosition':
        return `位置必须是 $、0 或完整的 <毫秒>-<序号>（如 1700000000000-0），收到「${id}」`
      case 'autoclaimStart':
        return `起点必须是完整的 <毫秒>-<序号>（从头扫是 0-0），收到「${id}」`
      case 'entry':
      default:
        return `「${id}」不是完整的消息 ID（<毫秒>-<序号>）`
    }
  },
  'redis.stream_invalid_fields': ({ max }) => `一条消息需要 1 至 ${count(max)} 个字段`,
  'redis.stream_too_large': ({ limitMib }) => `一条消息的内容上限为 ${count(limitMib)} MiB`,
  'redis.stream_id_too_small':
    'ID 必须大于这个 Stream 生成过的最大 ID。已删除的条目也算，所以表里能看到的最大 ID 不一定是它；不确定时用 * 让服务端生成',
  'redis.stream_id_zero': 'ID 必须大于 0-0',
  'redis.stream_too_many_ids': ({ operation, max, count: received }) => tooManyIds(operation, max, received),
  'redis.stream_invalid_threshold': ({ strategy, threshold }) =>
    strategy === 'minId'
      ? `ID 必须是 <毫秒> 或 <毫秒>-<序号>，收到「${threshold}」`
      : `保留条数必须是非负整数，收到「${threshold}」`,
  'redis.stream_invalid_consumer': '目标消费者的名字不能为空',
  'redis.stream_invalid_group': '消费组名不能为空',
  'redis.stream_no_group': '消费组不存在，可能已被删除',
  'redis.stream_group_exists': '已有同名的消费组',
  'redis.stream_key_missing': '这个 Stream 已不存在',
  'redis.stream_delete_partial': ({ deleted }) =>
    `删除中途失败：已确认删除 ${count(deleted)} 条，其余请重新加载后再删（重复删除是安全的）`,
  'redis.stream_ack_partial': ({ acked }) =>
    `确认中途失败：已确认 ${count(acked)} 条，其余请重新加载后再确认（重复确认是安全的）`,
  'redis.stream_claim_partial': ({ claimed }) =>
    `认领中途失败：已确认认领 ${count(claimed)} 条，其余请重新加载后再认领`,
  'redis.stream_autoclaim_partial': ({ claimed, cleaned }) =>
    cleaned > 0
      ? `批量认领中途失败：已确认认领 ${count(claimed)} 条、清理悬空引用 ${count(cleaned)} 条，其余请重新加载后再认领（重新执行是安全的，不增加投递次数）`
      : `批量认领中途失败：已确认认领 ${count(claimed)} 条，其余请重新加载后再认领（重新执行是安全的，不增加投递次数）`,
  'redis.stream_nack_partial': ({ released }) =>
    `释放中途失败：已确认释放 ${count(released)} 条，其余请重新加载后再释放（已释放的持有者为空，不要重复勾选）`,
  'redis.stream_nack_outcome_unknown':
    '释放的结果未知：请求超时或连接中断，这些消息可能已经释放了。请重新加载后看持有者是否已为空再决定（重复释放不是无害的，「不计为失败」每次都会再减一次投递次数）',
  'redis.stream_ack_delete_partial': ({ processed, deleted }) =>
    `确认并删除中途失败：已确认处理 ${count(processed)} 条（其中删除 ${count(deleted)} 条），其余请重新加载后再确认并删除（重复执行是安全的）`,
  'redis.stream_delete_ex_partial': ({ processed, deleted }) =>
    `删除中途失败：已确认处理 ${count(processed)} 条（其中删除 ${count(deleted)} 条），其余请重新加载后再删除（重复执行是安全的）`,
  'redis.stream_entry_missing': '条目已不存在：它已被删除或裁剪掉了',
  'redis.stream_field_missing':
    '条目里已经没有这个位置的字段：同一个 ID 现在是另一条内容（key 可能被删掉后用显式 ID 重建过）',
  'redis.stream_field_mismatch':
    '该位置的字段名与所选字段不符：同一个 ID 现在是另一条内容（key 可能被删掉后用显式 ID 重建过）',

  /* JSON */
  'redis.json_key_changed': '这个 Key 已不存在，或已不是 JSON',
  'redis.json_path_missing': '这个节点已不存在，可能刚被别处删除或改过',
  'redis.json_node_changed': '这个节点已变成别的类型，可能刚被别处改过',
  'redis.json_path_unaddressable': '服务端无法按路径访问这个字段名',
  'redis.json_keys_too_large': ({ limitMib }) => `字段名单超过 ${count(limitMib)} MiB，无法列出，请按名称打开字段`,
  'redis.json_path_exists': '已有同名字段，没有覆盖',
  'redis.json_text_too_large': ({ limitMib }) => `文本超过 ${count(limitMib)} MiB，无法以文本打开，请在树里查看`,
  'redis.json_invalid': ({ reason, line, column, name }) => jsonInvalid(reason, line, column, name),
  'redis.json_not_written': '服务端没有写入，无法判断原因',
  'redis.json_root_write_unavailable': 'Lua 脚本不可用，无法在保留过期时间的前提下整份写回；可以在树上按节点修改',

  /* 格式化器 */
  'formatter.command_missing': '没有填写格式化命令',
  'formatter.command_not_path': '未开启 shell 执行时，格式化命令必须是可执行文件的路径',
  'formatter.shell_not_found': '找不到系统命令行',
  'formatter.executable_not_found': ({ lookup, platform }) => executableNotFound(lookup, platform),
  'formatter.batch_needs_shell': 'Windows 批处理文件需要开启 shell 执行',
  'formatter.invalid_value': '要格式化的值不是有效的 Base64',
  'formatter.template_invalid': '格式化参数模板无法解析',
  'formatter.io_failed': '格式化器读写失败',
  'formatter.spawn_failed': '格式化命令无法启动',
  'formatter.working_dir_invalid': '格式化器的工作目录无效',

  /* 编解码器 */
  'codec.unsupported': '后端不支持这种编解码器',
  'codec.encode_failed': '编码失败',
  'codec.decode_failed': '解码失败',
  'codec.payload_too_large': '内容太大，无法编解码',

  /* 连接配置的存储 */
  'connection_store.not_found': '找不到这个连接配置',
  'connection_store.load_failed': '读取连接配置失败',
  'connection_store.save_failed': '保存连接配置失败',
  'connection_store.secret_unavailable': ({ backend }) => secretUnavailable(backend),
  'connection_store.secret_missing': ({ field }) => secretMissing(field),
  'connection_store.secret_read_failed': '读取连接凭据失败',
  'connection_store.secret_write_failed': '保存连接凭据失败',
  'connection_store.secret_delete_failed': '删除连接凭据失败',
} as const satisfies ErrorEntries

/**
 * Rust 侧数据结构的 TypeScript 镜像。
 *
 * 所有 `#[serde(rename_all = "camelCase")]` 的结构在这里都是 camelCase。
 * 改动 src-tauri/src/models.rs 时必须同步改这里 —— Tauri 不生成绑定，
 * 这份文件就是唯一的契约声明。
 */

/* ── 错误 ─────────────────────────────────────────────────
   AppError 通过 Serialize 落到前端时就是 AppErrorPayload。见 doc/backend/ipc-contract.md「错误」。 */

/** 错误句子里的一个参数。 */
export type ErrorArg = string | number

export interface AppErrorPayload {
  /** 稳定标识（如 `redis.readonly_write_rejected`），前端按它从词典取句子、按它分支。 */
  code: string
  /** 英文兜底：前端认不出 `code` 时才显示。界面上的句子由 `AppFault` 按 `code` 与 `args` 出。 */
  message: string
  /** 填进句子的命名参数，形状按 code 登记在 `ErrorArgsByCode`。前端自己造的错误没有。 */
  args?: Record<string, ErrorArg>
  /** 服务端、redis-rs、ssh、rustls 的原文，不翻译。 */
  detail: string | null
  /** 引起这个错误的错误，`AppFault` 把它渲染成 detail。前端自己造的错误没有。 */
  cause?: AppErrorPayload | null
  recoverable: boolean
}

/** 没有参数的 code。 */
type NoArgs = null

/** `redis.capability_unsupported`：入口守卫拦下时带理由（同置灰时那句话），运行时降级只有 `capability`。 */
export type CapabilityUnsupportedArgs =
  | { capability: CapabilityId }
  | ({ capability: CapabilityId } & CapabilityReason)

/**
 * 每个后端错误 code 的 args 形状。Rust 侧是 `src-tauri/src/error_codes.rs` 的登记表，两边手改；
 * Rust 的测试会检查每个 code 都在这里。`null` 表示没有参数。
 * 中英词典的 `errors` 按它约束：少登记一个 code、参数对不上，vue-tsc 直接报错。
 */
export interface ErrorArgsByCode {
  /* 连接与命令：detail 是外部原文 */
  'redis.connection_config_invalid': NoArgs
  'redis.connection_failed': NoArgs
  'redis.tls_failed': NoArgs
  'redis.cluster_failed': NoArgs
  'redis.sentinel_failed': NoArgs
  'redis.command_failed': NoArgs
  /** 认不出被拒的命令时没有 `command`（Redis 6 的脚本内拒绝）。 */
  'redis.permission_denied': { command?: string }
  'redis.capability_unsupported': CapabilityUnsupportedArgs
  'redis.connection_not_found': NoArgs
  /** detail 是命令名。 */
  'redis.readonly_write_rejected': NoArgs
  'redis.cli_command_rejected': { command: string; rule: CliRejectionRule; limitSecs?: number }
  'redis.invalid_command': NoArgs
  'redis.invalid_key': NoArgs
  'native.failed': NoArgs
  'redis.task_not_found': NoArgs
  'redis.task_cancelled': NoArgs
  'redis.task_failed': NoArgs
  'redis.task_invalid_request': NoArgs

  /* 连接配置 */
  'config.host_required': NoArgs
  'config.cluster_with_sentinel': NoArgs
  'config.sentinel_master_required': NoArgs
  'config.ssh_host_required': NoArgs
  'config.ssh_auth_required': NoArgs
  'config.tls_key_pair': NoArgs
  'tls.file_unreadable': { file: 'ca' | 'cert' | 'key'; path: string }
  'ssh.connect_timeout': { host: string; port: number; seconds: number }
  'ssh.connect_failed': { host: string; port: number }
  'ssh.auth_timeout': { method: SshAuthMethod; seconds: number }
  'ssh.auth_failed': { method: SshAuthMethod }
  'ssh.key_unreadable': { path: string }
  'ssh.auth_rejected': NoArgs
  'ssh.listener_failed': NoArgs
  'cluster.invalid_node_address': { address: string }
  'cluster.no_healthy_masters': NoArgs
  'sentinel.master_not_returned': NoArgs
  'redis.dedicated_cluster_unsupported': NoArgs
  'redis.dedicated_servername_unsupported': NoArgs

  /* TTL 与 key 名 */
  'ttl.relative_too_short': NoArgs
  'ttl.absolute_in_past': NoArgs
  'ttl.field_too_far': NoArgs
  'key.name_empty': NoArgs

  /* 导入的行格式 */
  'import.csv_column_count': NoArgs
  'import.csv_invalid_key': NoArgs
  'import.csv_invalid_payload': NoArgs
  'import.csv_invalid_ttl': NoArgs

  /* 新建与克隆 */
  'redis.key_exists': NoArgs
  'redis.key_source_missing': NoArgs
  'redis.key_source_expired': NoArgs
  'redis.key_invalid_expiry': NoArgs
  'redis.key_expiry_in_past': NoArgs
  'redis.key_too_large': { limitMib: number }
  'redis.key_initial_too_large': { limitMib: number }
  'redis.key_invalid_base64': NoArgs
  'redis.key_row_count': { max: number }
  'redis.key_duplicate_field': NoArgs
  'redis.key_duplicate_member': NoArgs
  'redis.key_invalid_score': NoArgs
  'redis.key_score_nan': NoArgs
  'redis.key_read_timeout': NoArgs
  'redis.key_unavailable': NoArgs
  'redis.key_unsupported': NoArgs
  'redis.key_outcome_unknown': NoArgs
  'redis.key_outcome_interrupted': NoArgs
  'redis.key_incompatible': NoArgs
  'redis.key_invalid_target': NoArgs
  'redis.clone_committing': NoArgs

  /* 保留 TTL 的写法都走不通：cause 是 scripting 的能力错误 */
  'redis.string_keep_ttl_unavailable': NoArgs
  'redis.hash_ttl_write_unavailable': NoArgs
  'redis.hash_keep_ttl_unavailable': NoArgs
  'redis.hash_rename_unavailable': NoArgs

  /* Stream */
  'redis.stream_invalid_count': { what: 'pending' | 'autoclaim'; max: number; count: number }
  'redis.stream_invalid_id': {
    form: 'add' | 'entry' | 'groupPosition' | 'autoclaimStart'
    id: string
  }
  'redis.stream_invalid_fields': { max: number }
  'redis.stream_too_large': { limitMib: number }
  'redis.stream_id_too_small': NoArgs
  'redis.stream_id_zero': NoArgs
  'redis.stream_too_many_ids': { operation: StreamBatchOperation; max: number; count: number }
  'redis.stream_invalid_threshold': { strategy: 'maxLen' | 'minId'; threshold: string }
  'redis.stream_invalid_consumer': NoArgs
  'redis.stream_invalid_group': NoArgs
  'redis.stream_no_group': NoArgs
  'redis.stream_group_exists': NoArgs
  'redis.stream_key_missing': NoArgs
  /* 中途失败：args 是已确认的部分，cause 是原错误。前端按 `_partial` 后缀认 */
  'redis.stream_delete_partial': { deleted: number }
  'redis.stream_ack_partial': { acked: number }
  'redis.stream_claim_partial': { claimed: number }
  'redis.stream_autoclaim_partial': { claimed: number; cleaned: number }
  'redis.stream_nack_partial': { released: number }
  /** 第一块就超时或断线，可能已经释放了。cause 是原错误。 */
  'redis.stream_nack_outcome_unknown': NoArgs
  'redis.stream_ack_delete_partial': { processed: number; deleted: number }
  'redis.stream_delete_ex_partial': { processed: number; deleted: number }
  'redis.stream_entry_missing': NoArgs
  'redis.stream_field_missing': NoArgs
  'redis.stream_field_mismatch': NoArgs
  /* JSON（`json.rs`）。见 doc/backend/json.md「错误」 */
  /** key 已不存在或已不是 JSON。查看器据此发 `vanished` */
  'redis.json_key_changed': NoArgs
  'redis.json_path_missing': NoArgs
  /** 路径还在，但节点已不是要求的种类（展开的对象变成了数组、完整值的目标不再是字符串……） */
  'redis.json_node_changed': NoArgs
  'redis.json_path_unaddressable': NoArgs
  'redis.json_keys_too_large': { limitMib: number }
  'redis.json_text_too_large': { limitMib: number }
  /** 新增字段时名字已被占用 */
  'redis.json_path_exists': NoArgs
  /**
   * `line` 从 1 起（按 `\n` 分行）；`column` 是行内的 UTF-8 **字节**序号，从 1 起（serde_json 的口径），
   * 前端换算成编辑器的列。`duplicateKey` 时 `name` 是重复的键，位置指向它第二次出现处
   */
  'redis.json_invalid': { reason: JsonInvalidReason; line?: number; column?: number; name?: string }
  /** 写入没有生效（回 nil、或回了不是语法拒绝的错误），回读也判不出原因。detail 是服务端的原始回复 */
  'redis.json_not_written': NoArgs
  /** `scripting` 不可用，不能整份写回根路径。cause 是能力错误 */
  'redis.json_root_write_unavailable': NoArgs

  /* 格式化器：detail 是系统调用的原文或出问题的命令、路径 */
  'formatter.command_missing': NoArgs
  'formatter.command_not_path': NoArgs
  'formatter.shell_not_found': NoArgs
  /**
   * detail 是填的命令。`lookup`：`file` 是填的路径不是文件，`path` 是 `PATH` 里没有。`platform` 由后端判：
   * 非 Windows 上图形应用的 `PATH` 与终端里的不同，句子要说明这点。
   */
  'formatter.executable_not_found': { lookup: 'file' | 'path'; platform: 'windows' | 'macos' | 'linux' }
  'formatter.batch_needs_shell': NoArgs
  'formatter.invalid_value': NoArgs
  'formatter.template_invalid': NoArgs
  'formatter.io_failed': NoArgs
  'formatter.spawn_failed': NoArgs
  'formatter.working_dir_invalid': NoArgs

  /* 编解码器 */
  'codec.unsupported': NoArgs
  'codec.encode_failed': NoArgs
  'codec.decode_failed': NoArgs
  'codec.payload_too_large': NoArgs

  /* 连接配置的存储 */
  'connection_store.not_found': NoArgs
  'connection_store.load_failed': NoArgs
  'connection_store.save_failed': NoArgs
  'connection_store.secret_unavailable': { backend: KeychainBackend }
  'connection_store.secret_missing': { field: SecretField }
  'connection_store.secret_read_failed': NoArgs
  'connection_store.secret_write_failed': NoArgs
  'connection_store.secret_delete_failed': NoArgs
}

/** 后端全部错误 code。`frontend.unexpected` 之类前端自己造的 code 不在里面，显示 `message` 原文。 */
export type ErrorCode = keyof ErrorArgsByCode

/** CLI 拦下一条命令的规则：九条会话状态规则加两种等待上限。见 doc/backend/sessions.md「CLI 不能改会话的连接状态」。 */
export type CliRejectionRule =
  | 'dbSwitch'
  | 'transaction'
  | 'pubSub'
  | 'monitor'
  | 'replication'
  | 'quit'
  | 'clientReply'
  | 'protocol'
  | 'auth'
  | 'unboundedBlock'
  | 'sessionWait'

export type SshAuthMethod = 'password' | 'publicKey'

/** 带 ID 清单的 Stream 写命令，`redis.stream_too_many_ids` 按它说是哪一种操作。 */
export type StreamBatchOperation = 'delete' | 'ack' | 'claim' | 'nack' | 'ackDelete'

/** 系统密钥链的后端实现，对应 Rust `credential_store::KEYCHAIN_BACKEND`。 */
export type KeychainBackend = 'windows' | 'macos' | 'secret-service'

/** 存在系统密钥链里的连接秘密字段，对应 Rust `credential_store::SecretField`。 */
export type SecretField = 'redisAuth' | 'sshPassword' | 'sshPassphrase' | 'sentinelNodePassword'

/* ── 连接配置 ─────────────────────────────────────────── */

export interface SslOptions {
  key: string | null
  cert: string | null
  ca: string | null
  servername: string | null
  insecure: boolean | null
}

export interface SshOptions {
  host: string
  port: number
  username: string
  password?: string | null
  privatekey?: string | null
  privatekeybookmark?: string | null
  passphrase?: string | null
  timeout?: number | null
}

export interface SentinelOptions {
  masterName: string
  nodePassword?: string | null
}

/** redis_open_connection 的入参。存储态的连接请用 redis_open_stored_connection。 */
export interface ConnectionConfig {
  host: string
  port: number
  auth?: string | null
  username?: string | null
  db?: number | null
  name?: string | null
  separator?: string | null
  connectionReadOnly?: boolean | null
  cluster?: boolean | null
  sslOptions?: SslOptions | null
  sshOptions?: SshOptions | null
  sentinelOptions?: SentinelOptions | null
}

/** 列表项。凡是 has* 字段都表示"密钥链里存了这个秘密"，秘密本身永不出后端。 */
export interface ConnectionSummary {
  key: string
  name: string
  host: string
  port: number
  username: string | null
  sshHost: string | null
  sshPort: number | null
  sshUsername: string | null
  sentinelMasterName: string | null
  order: number | null
  color: string | null
  cluster: boolean
  readonly: boolean
  sshEnabled: boolean
  tlsEnabled: boolean
  sentinelEnabled: boolean
  hasAuth: boolean
  hasSshPassword: boolean
  hasSshPassphrase: boolean
  hasSentinelNodePassword: boolean
  hasTlsKey: boolean
  hasTlsCert: boolean
  hasTlsCa: boolean
}

export interface ConnectionStoreSshDraft {
  host: string
  port: number
  username: string
  password?: string | null
  clearPassword?: boolean | null
  privatekey?: string | null
  privatekeybookmark?: string | null
  passphrase?: string | null
  clearPassphrase?: boolean | null
  timeout?: number | null
}

export interface ConnectionStoreSentinelDraft {
  masterName: string
  nodePassword?: string | null
  clearNodePassword?: boolean | null
}

/** connection_store_get 的返回：密码字段一律为 null，只有 has* 标志。 */
export interface ConnectionEditDraft {
  key: string | null
  name: string | null
  host: string
  port: number
  username: string | null
  db: number | null
  separator: string | null
  connectionReadOnly: boolean | null
  cluster: boolean | null
  color: string | null
  order: number | null
  auth: string | null
  sslOptions: SslOptions | null
  sshOptions: ConnectionStoreSshDraft | null
  sentinelOptions: ConnectionStoreSentinelDraft | null
  hasAuth: boolean
  hasSshPassword: boolean
  hasSshPassphrase: boolean
  hasSentinelNodePassword: boolean
}

/**
 * connection_store_save 的入参。
 * 秘密字段的三态语义：undefined/null = 保持不变，字符串 = 覆写，
 * clearAuth/clearPassword/... = true 表示从密钥链里删除。
 */
export interface ConnectionSaveDraft {
  key?: string | null
  name?: string | null
  host: string
  port: number
  username?: string | null
  db?: number | null
  separator?: string | null
  connectionReadOnly?: boolean | null
  cluster?: boolean | null
  color?: string | null
  order?: number | null
  auth?: string | null
  clearAuth?: boolean | null
  sslOptions?: SslOptions | null
  sshOptions?: ConnectionStoreSshDraft | null
  sentinelOptions?: ConnectionStoreSentinelDraft | null
}

/** connection_store_save 的返回。密钥链不可用时配置照常保存，未保存的秘密字段列在 `unsavedSecrets` 里。 */
export interface ConnectionSaveResult {
  summary: ConnectionSummary
  unsavedSecrets: SecretField[]
}

/** redis_open_stored_connection 的可选临时凭据（仅本次运行有效，不落盘）。 */
export interface TransientSecrets {
  redisAuth?: string | null
  sshPassword?: string | null
  sshPassphrase?: string | null
  sentinelNodePassword?: string | null
}

export interface ConnectionMigrationResult {
  migrated: string[]
  migratedIndexes: number[]
  skipped: string[]
  failed: string[]
}

export interface ConnectionOpened {
  connectionId: string
  connectionName: string
  /**
   * 这个会话的只读状态，与后端 `writable_runtime` 判的是同一个值。
   * 只读性属于**会话**而不是连接配置：会话在建立时就把它定死了，
   * 之后改配置也不会作用到它身上。所以前端只认这个字段，
   * 不要再从 ConnectionSummary / 编辑草稿自己推断一遍。
   */
  readonly: boolean
  /** 这是什么实现、什么版本。展示时写实现名 + `version`（「Valkey 8.1.1」），不要写 compatVersion。 */
  server: ServerIdentity
  /**
   * 建连时的能力判定，会话内可能被降级（`redis://capability-change`）。
   * 见 doc/backend/capabilities.md。
   */
  capabilities: Capabilities
}

/* ── 服务端身份与能力（Rust `services/capabilities.rs` 的镜像）──────── */

export type ServerFlavor = 'redis' | 'valkey' | 'dragonfly' | 'keydb' | 'unknown'

export interface ServerIdentity {
  flavor: ServerFlavor
  /** 实现自己的版本号（valkey_version / dragonfly_version / redis_version）。 */
  version: string | null
  /** `redis_version` 原值，只用于展示与排障：兼容实现在这里报的是兼容声明，不是能力集。 */
  compatVersion: string | null
}

/** 注册表的键。Rust 侧是 `CapabilityId` 枚举，两边手改。 */
export const CAPABILITY_IDS = {
  expireConditions: 'expireConditions',
  setKeepTtl: 'setKeepTtl',
  scripting: 'scripting',
  xtrimMinId: 'xtrimMinId',
  hashFieldTtl: 'hashFieldTtl',
  hashSetEx: 'hashSetEx',
  xautoclaim: 'xautoclaim',
  xnack: 'xnack',
  xackdel: 'xackdel',
  streamRefPolicy: 'streamRefPolicy',
  xtrimRefPolicy: 'xtrimRefPolicy',
} as const
export type CapabilityId = (typeof CAPABILITY_IDS)[keyof typeof CAPABILITY_IDS]

export type CapabilityState = 'supported' | 'unsupported' | 'unknown'

export interface Capability {
  state: CapabilityState
  /**
   * 按登记项的「未知时」策略折算后的结论。**界面只认它**：unknown 算能用还是不能用，
   * 每一项不同，判断依据只有后端的注册表知道。
   */
  usable: boolean
  /**
   * 结论的依据。判断只在后端，前端按 `kind` 措辞（`lib/capabilities.ts`），unknown 时再按 `usable`
   * 接上「照常尝试」或「按不支持处理」。前端不要自己拼「该服务端是 Redis x」。
   */
  reason: CapabilityReason
}

/**
 * `server` 是「Valkey 8.1.10」这类标签，不翻译。`compatVersion` 只在兼容声明与真实版本不同时有
 * （Valkey 8 的 `redis_version` 固定报 7.2.4）；作为错误的 args 平铺时没有就不出现。
 */
interface ServerLabel {
  server: string
  compatVersion?: string | null
}

/** 能力结论的依据，Rust `capabilities::CapabilityReason` 的镜像。见 doc/backend/capabilities.md「三态与 `usable`」。 */
export type CapabilityReason =
  /** 命令级判据：`COMMAND INFO` 里有这条命令。 */
  | { kind: 'commandListed'; command: string }
  /** 参数级判据：该实现、该版本支持。 */
  | ({ kind: 'available' } & ServerLabel)
  /** 参数级判据：版本不够。`flavor` 是实现名，`min` 是「7.0」。 */
  | ({ kind: 'needsVersion'; flavor: string; min: string } & ServerLabel)
  /** 命令不存在或已被 `rename-command` 改名。 */
  | { kind: 'commandMissing'; command: string }
  /** 读不到服务端版本（`INFO` 被 ACL 或 `rename-command` 拒绝）。 */
  | { kind: 'versionUnreadable' }
  /** 该实现没在注册表的 `since` 里登记。 */
  | ({ kind: 'flavorUnregistered' } & ServerLabel)
  /** `COMMAND` 被 ACL 拒绝。 */
  | { kind: 'probeDenied' }
  /** `COMMAND INFO` 因为别的原因拿不到。 */
  | { kind: 'probeUnavailable' }
  /** 受保护的命令被服务端以「不认识」拒绝，本会话内降为不支持。 */
  | { kind: 'rejectedAtRuntime' }

export type Capabilities = Record<CapabilityId, Capability>

export interface CapabilityChangeEvent {
  connectionId: string
  id: CapabilityId
  capability: Capability
}

/* ── 命令与值 ─────────────────────────────────────────── */

/**
 * RedisValue 是 `#[serde(untagged)]`，所以线上形态就是裸 JSON：
 *   Null → null / String → string / Integer → number
 *   Array → RedisValue[] / Object → { type: ..., ... }
 *
 * Object 分支带 type 判别字段，二进制、double、map 等都走这里。
 * 注意 Integer 是裸 number 而 Double 是 { type: 'double' }：
 * 判断数值时两条路都要走到。
 */
export type RedisValue =
  | null
  | string
  | number
  | RedisValue[]
  | RedisValueObject

export type RedisValueObject =
  | { type: 'binary'; base64: string }
  | { type: 'map'; entries: Array<{ key: RedisValue; value: RedisValue }> }
  | { type: 'attribute'; data: RedisValue; attributes: Array<{ key: RedisValue; value: RedisValue }> }
  | { type: 'double'; value: number | string }
  | { type: 'boolean'; value: boolean }
  | { type: 'verbatimString'; format: string; value: string }
  | { type: 'bigNumber'; value: string }
  | { type: 'push'; kind: string; data: RedisValue[] }
  | { type: 'serverError'; value: string }
  | { type: 'unsupported'; value: string }

/**
 * 值的统一形状，语义化取值命令一律用它。
 *
 * `text` 与 `base64` 恰好有一个非空：字节是合法 UTF-8 时只给 `text`
 * （UTF-8 可无损还原字节，不必每个值多传一份 base64），否则只给 `base64`。
 * 消费方一律 `text ?? base64`，只在展示层分支，不在结构上分支 ——
 * 这正是 `RedisValue` 的 String/Object 双形状要避免的。
 * 见 doc/backend/ipc-contract.md「RedisText」。
 */
export interface RedisText {
  text: string | null
  base64: string | null
  /**
   * 被截断时的原始总字节数，未截断为 null。
   * 非 null 时界面必须写出"显示前 N / 共 M"，且**编辑器必须只读** ——
   * 保存一个截断过的值会毁掉用户的数据。
   */
  totalBytes: number | null
}

export interface CommandResult {
  command: string
  value: RedisValue
  elapsedMs: number
}

/* ── Key 扫描与详情 ───────────────────────────────────── */

export interface KeyEntry {
  /**
   * key 是任意字节：合法 UTF-8 给 `text`，否则给 `base64`；`totalBytes` 恒为 null。
   * 进了前端先换成身份 `keyId(key)`（`lib/redisKey.ts`），不要直接拿它比较或显示。
   */
  key: RedisText
  /**
   * SCAN 不带类型，由后端在同一次往返里 pipeline 一批 TYPE 补上。
   * 模块类型由后端换成稳定 id（`ReJSON-RL` → `json`），没登记的原样透传。
   */
  keyType: string | null
  /** 只在 scanKeys 传了 withTtl 时才有；-1 = 永不过期。 */
  ttl: number | null
}

export interface KeyListResult {
  keys: KeyEntry[]
  cursor: string
  /** SCAN 游标回到 0。计数在此之前一律显示为 `312+`。 */
  completed: boolean
}

/**
 * Key 元信息头需要的全部字段，一次 IPC 拿回。
 *
 * size / encoding / memory / slot 都可能为 null —— 命令可能被 ACL 或
 * rename-command 拒掉、槽位只有集群才有。后端用 Option 表达"可能没有"，
 * 前端照实显示为空即可，不用再逐条 try/catch。
 */
export interface KeyMeta {
  key: RedisText
  /** null = key 不存在（TYPE 返回 none）。口径同 `KeyEntry.keyType` */
  keyType: string | null
  /** -1 = 永不过期，-2 = key 不存在，其余为剩余秒数 */
  ttl: number
  /**
   * STRING 是字节数，其余类型是成员数。JSON 按根的种类：对象是字段数、数组是项数、
   * 字符串是字节数，其他标量为 null
   */
  size: number | null
  /** 只有内建类型才有：模块类型（含 json）不发 OBJECT ENCODING */
  encoding: string | null
  memory: number | null
  slot: number | null
  /**
   * HyperLogLog 是 string 的**子形态**而不是第七种类型：TYPE 就返回 string，
   * keyType 不动、树与标签的圆点沿用 string 色。非空时 KeyTab 换用 HllViewer。
   * 识别只在打开 key 时做（后端 GETRANGE 0 15 校验 HYLL 头），SCAN 不做。
   */
  hll: HllMeta | null
  /**
   * keyType 是 json 且 `JSON.TYPE key $` 读得出来时非空；那一格被 ACL 挡掉或改名时为 null，
   * size 也随之为 null。
   */
  json: JsonMeta | null
}

export interface HllMeta {
  /** 头部第 5 字节：dense 定长 12,304 B，sparse 变长 */
  encoding: 'dense' | 'sparse'
}

/** 镜像 models.rs 的 `JsonMeta`。 */
export interface JsonMeta {
  /** 根节点的种类 */
  root: JsonKind
  /**
   * 打开时默认用哪种视图：`memory` 拿得到且不超过 STRING 自动打开时的搬运预算 → `text`；
   * 否则（含 `MEMORY` 被挡、改名）→ `tree`。宁可多点一下，也不在大文档上整份 `GET`。
   */
  defaultView: 'text' | 'tree'
  /** 根节点「以文本打开」的预检，用元信息已经取到的 `MEMORY USAGE` 算，不多发命令 */
  text: JsonTextBudget
}

/**
 * 「以文本打开 / 编辑」的预检。`memory` 是估计值（根是 `MEMORY USAGE`，子树是 `JSON.DEBUG MEMORY`），
 * 拿不到为 null（被 ACL 挡掉、改名；回 0 也视同拿不到——Dragonfly 对标量节点的 `JSON.DEBUG MEMORY` 回 0）。
 * 这一道偏保守，只用来不白搬一次大文档；权威的是取回之后按文本字节的复核（`redis.json_text_too_large`）。
 */
export interface JsonTextBudget {
  memory: number | null
  /** 文本的上限字节数 */
  limit: number
  /** `memory` 非空且超过 `limit`：入口置灰并写明原因，不发 `GET` */
  blocked: boolean
}

/**
 * 镜像 models.rs 的 `JsonKind`。`JSON.TYPE` 的 integer 由后端归并成 number：界面不区分两者，
 * 标量的种类以 `JSON.GET` 回来的字面量为准。
 */
export type JsonKind = 'object' | 'array' | 'string' | 'number' | 'boolean' | 'null'

/* ── JSON 查看器 ──────────────────────────────────────
   镜像 services/json.rs。见 doc/backend/json.md。 */

/**
 * 路径的一段：对象的字段名（字节，base64）或数组下标（非负）。路径是段数组，`[]` 是根。
 * **JSONPath 只在后端拼**，前端从不拼：名字的转义规则只有一份，在 Rust 里。
 * 名字用字节传，和 key 名同一个理由：valkey-json 接受非 UTF-8 的字符串。
 */
export type JsonSegment = { name: string } | { index: number }

/** 一个节点的值摘要。 */
export type JsonValue =
  | { kind: 'object'; len: number }
  | { kind: 'array'; len: number }
  /**
   * `bytes` 是 `JSON.STRLEN`（UTF-8 字节数）。`value` 为 null：超过成员值上限，没有取，
   * 由「加载完整值」走 `getFullValue({ kind: 'json' })`。解不成 UTF-8 时是 base64，只读。
   */
  | { kind: 'string'; bytes: number; value: RedisText | null }
  /** 服务端回的数字字面量原文（大整数、`1.0`、`-0.0` 原样），不经过任何数值转换 */
  | { kind: 'number'; literal: string }
  | { kind: 'boolean'; value: boolean }
  | { kind: 'null' }

/** 窗口里的一格。 */
export type JsonEntry =
  | { state: 'ok'; value: JsonValue }
  /** 名字 / 下标已经不在了（展开之后被别处删掉） */
  | { state: 'missing' }
  /** 两批读取之间被改过，值和第一批对不上：不显示错配的值，给刷新 */
  | { state: 'stale' }
  /**
   * 这个名字没法按路径访问：服务端以错误拒绝了由它拼出的路径（Dragonfly 的 `@type`、valkey-json 含 NUL 的名字……），
   * 或者这个名字拼不出各家都不会读错的路径（首尾是空白、含反斜杠……：有的服务端会把它静默读写成另一个字段，所以后端不发）。
   * 见 doc/backend/json.md「路径」。
   */
  | { state: 'unaddressable' }

export type JsonObjectKeys =
  /** `names` 是 `JSON.OBJKEYS` 的完整名单。名字是定位符，**绝不截断** */
  | { status: 'listed'; len: number; names: RedisText[] }
  /**
   * 字段数超过默认门槛，没有发 `OBJKEYS`。`canForce`：没超过硬门槛，可以带 `force` 再请求一次（「仍然列出」）。
   * 两个门槛是后端常量，前端只按这里出入口。
   */
  | { status: 'tooWide'; len: number; canForce: boolean }

/**
 * 写入的值。`json`：用户的 JSON 文本（UTF-8 字节的 base64），后端校验后**原样发送**，不重新序列化；
 * `string`：字符串内容的字节（base64），后端编码成 JSON 字符串字面量。
 */
export type JsonInput = { kind: 'json'; base64: string } | { kind: 'string'; base64: string }

/** `redis.json_invalid` 的原因：不是单个 JSON 值 / 有重复键 / 字符串内容不是 UTF-8。 */
export type JsonInvalidReason = 'syntax' | 'duplicateKey' | 'notUtf8'

export interface JsonArrayWindow {
  /** 当前的 `ARRLEN`：和展开时可能不同（别处增删过） */
  len: number
  /** 从 `start` 起的条目；数组变短时少于请求的 `count` */
  entries: JsonEntry[]
}

/* ── HyperLogLog 结构查看器 ───────────────────────────
   镜像 services/hll.rs。所有字段按"能解析到哪一层"降级：
   伪魔数 → header 为 null；sparse 损坏 → registersBase64 为 null；
   dense 截断 → 数组仍是 16,384 长（缺失补零），validRegisters 划界。 */

export interface HllHeaderInfo {
  encoding: 'dense' | 'sparse'
  /** 头部缓存的基数（已剥掉失效标记位） */
  cachedCard: number
  /** 最高 bit 为 1：缓存自上次写入后未重算，读它得不到可信基数 */
  cacheStale: boolean
}

/**
 * 位图模式的一个窗口（`redis_get_string_range`）。
 *
 * `data` 是 `[offset, offset+length)` 里真实存在的字节，**不是截断**：它的 `totalBytes`
 * 恒为 null，值的总长在 `strlen`。见 doc/backend/ipc-contract.md「位图」。
 */
export interface StringRange {
  strlen: number
  data: RedisText
}

/**
 * `redis_bitpos` 的结果。命中时 `position` 是 bit offset；没命中时从 `scannedToByte`
 * 接着找。`scannedToByte < strlen` 说明是扫描上限（16 MiB）到了，而不是到了末尾。
 */
export interface BitposResult {
  position: number | null
  scannedToByte: number
  strlen: number
}

export interface HllInspect {
  header: HllHeaderInfo | null
  /** 展开后的寄存器，一字节一个值（0–63），恒 16,384 长 */
  registersBase64: string | null
  /** 可信寄存器个数；dense 截断时小于 16,384，缺失段画成占位 */
  validRegisters: number
  totalRegisters: number
  /** 服务端 STRLEN 报告的实际字节数 */
  actualBytes: number
  /** dense 恒 12,304；sparse 变长为 null */
  expectedBytes: number | null
}

/* ── 按类型划分的取值 ─────────────────────────────────
   参数与返回形状按每种类型真实的分页语义设计，不做统一抽象：
     Hash / Set   游标（无序、可能重复、COUNT 是提示不是保证）
     List / ZSet  下标区间（有序、精确 —— SCAN 家族给不了顺序）
     Stream       ID 区间（开闭语义特殊）
   见 doc/backend/ipc-contract.md「参数形状按分页语义」。 */

export interface HashEntry {
  field: RedisText
  value: RedisText
  /**
   * 字段剩余秒数（`HTTL`）。只有 Hash 分页在能力 hashFieldTtl 可用时才随页取回；
   * Stream 条目的字段对复用这个形状，永远没有它。
   * 缺省 / null = 没取（服务端没有字段 TTL，或这一页取 TTL 失败）；-1 不过期；
   * -2 = HSCAN 与 HTTL 之间字段已经消失（过期或被删）。
   */
  ttl?: number | null
}

/**
 * 设置字段 TTL 的逐字段结局，顺序与请求的 fieldsBase64 一致。
 * HEXPIRE / HEXPIREAT：-2 missing、0 conditionNotMet、1 applied、2 deleted（到期时刻已过，字段被删）；
 * HPERSIST：-2 missing、-1 noTtl（本来就不过期）、1 applied。
 */
export type HashFieldTtlOutcome = 'applied' | 'deleted' | 'missing' | 'conditionNotMet' | 'noTtl'

/** 新增字段时随值一起写下的过期时间：relative 是秒数，absolute 是 unix 秒。 */
export interface HashFieldInitialTtl {
  mode: 'relative' | 'absolute'
  value: number
}

/** completed 是游标回到 0，不是"取够了"。 */
export interface HashPage {
  entries: HashEntry[]
  cursor: string
  completed: boolean
}

export interface MemberPage {
  members: RedisText[]
  cursor: string
  completed: boolean
}

/** 下标分页靠 total 判断边界，不像游标分页靠 cursor 回零。 */
export interface ListPage {
  items: RedisText[]
  /** 本页第一条在整个列表中的下标，用来显示行号 */
  start: number
  total: number
}

export interface ZSetMember {
  member: RedisText
  /** 分数是字符串：Redis 的分数是 double，inf / -inf 合法而 JSON 装不下 */
  score: string
}

export interface ZSetPage {
  members: ZSetMember[]
  start: number
  total: number
}

export interface StreamEntry {
  id: string
  fields: HashEntry[]
}

export interface StreamPage {
  entries: StreamEntry[]
  total: number
}

/** XADD 的一对字段；字段名与值都是原始字节的 base64，允许重名。 */
export interface StreamFieldInput {
  fieldBase64: string
  valueBase64: string
}

/** XTRIM 的两种方式：`maxLen` 保留最新 N 条，`minId` 删除早于某 ID 的条目。 */
export type StreamTrimStrategy = 'maxLen' | 'minId'

/**
 * `XINFO GROUPS` 的一行。组名是任意字节、要原样发回服务端：行键与命令参数用 `base64Of(name)`
 * （`groupBase64`），显示用 `textOf(name)`。不截断，`totalBytes` 恒为 null。
 */
export interface StreamGroup {
  name: RedisText
  consumers: number
  pending: number
  lastDeliveredId: string
  /** `entries-read`：回复里有才有（7.0 起），服务端算不出时也是 null。 */
  entriesRead: number | null
  /** `lag`：还没投递给这个组的条目数。同上，服务端算不出时是 null。 */
  lag: number | null
}

/** `XINFO CONSUMERS` 的一行。 */
export interface StreamConsumer {
  /** 原样发回时用 `base64Of(name)`（`consumerBase64`）。 */
  name: RedisText
  pending: number
  /**
   * `idle` 原值。7.2 起是「距上次尝试交互」，之前是「距上次被投递」——字段名相同、含义随服务端变。
   */
  idleMs: number
  /** `inactive`（7.2 起）：距上次成功交互。null = 回复里没有；-1 = 从未成功交互过。 */
  inactiveMs: number | null
}

/** `XPENDING key group` 的汇总。PEL 为空时 `minId` / `maxId` 为 null、`consumers` 为空。 */
export interface StreamPendingSummary {
  count: number
  minId: string | null
  maxId: string | null
  consumers: { name: RedisText; count: number }[]
}

/** PEL 明细的一行。 */
export interface StreamPendingEntry {
  id: string
  consumer: RedisText
  /** 闲置毫秒数。被 XNACK 释放、还没被人认领的是 -1。 */
  idleMs: number
  /**
   * 投递次数。可能是 `LLONG_MAX`（`XNACK FATAL` 的标记），超出 `Number.MAX_SAFE_INTEGER`，
   * 到 JS 里已经失真，不要当精确数字展示。
   */
  deliveries: number
}

/** `redis_get_stream_pending` 的一页。 */
export interface StreamPendingPage {
  entries: StreamPendingEntry[]
  /**
   * 这次扫描到的最后一个 ID：下一页以 `(${next}` 为 `start` 接着读；区间已经扫完时为 null。
   * 按闲置筛选时一次调用的扫描量有上限，页可能不满甚至是空的而 `next` 不是 null ——
   * 读没读完只看它，不看这页满没满。
   */
  next: string | null
}

/** `redis_stream_autoclaim` 的结果。 */
export interface StreamAutoclaimResult {
  /** 认领到的 ID。 */
  claimed: string[]
  /** 条目已不存在、被服务端顺手从 PEL 清掉的 ID（7.0 起；6.2 恒空）。 */
  deleted: string[]
  /** 下一次从哪里接着扫；`'0-0'` 表示扫完了。 */
  next: string
}

/**
 * XNACK 的模式，只差在投递次数：`silent` 减一（撤销这次投递），`fail` 不变，
 * `fatal` 置为 `LLONG_MAX`（永久失败的标记）。
 */
export type StreamNackMode = 'silent' | 'fail' | 'fatal'

/**
 * 删除条目时怎么处理各消费组 PEL 里对它的引用（Redis 8.2 起的 `XACKDEL` / `XDELEX` / `XTRIM` 策略；
 * Valkey 9.2 起有 `XACKDEL` 与 `XDELEX`，还没有 `XTRIM` 的策略参数）：
 * `keepRef` 删条目、引用留着悬空（同 `XDEL`）；`delRef` 连所有组的引用一起移除；
 * `acked` 只删已被所有组读取并确认的。
 */
export type StreamRefPolicy = 'keepRef' | 'delRef' | 'acked'

/**
 * `XACKDEL` / `XDELEX` 逐 ID 的结局（回复码按值直译）：
 * `deleted`（1）删掉了；`missing`（-1）`XDELEX` 是流里没有，`XACKDEL` 是这个组的 PEL 里没有（既没确认也没删）；
 * `referenced`（2）`acked` 下还有组没读到或没确认，条目留着。
 */
export type StreamDeleteOutcome = 'deleted' | 'missing' | 'referenced'

/** `redis_get_stream_pending` 的查询：ID 区间 + 筛选，改筛选即重读。 */
export interface StreamPendingQuery {
  /** `-` / `+` / ID；续页从上一页的 `next` 开排他：`(${next}`。 */
  start: string
  end: string
  /** 1 … 1000，越界后端报 `redis.stream_invalid_count`。 */
  count: number
  /** 只看这个消费者持有的：`base64Of(consumer.name)`。 */
  consumerBase64?: string | null
  /** 只看闲置至少这么久的（毫秒）。后端分批读出后自己筛，所有版本可用；0 与不给等价。 */
  minIdleMs?: number | null
}

/**
 * 一个值在库里的定位符，`redis_get_full_value` 的入参。
 *
 * **这不是 redis_get_key_detail 的覆辙**：那个撑不住是因为它把三种不同的
 * 分页语义（游标 / 下标 / ID 区间）塞进一个签名，参数互斥、返回形状随类型变。
 * 这里是同一个语义（按定位符取单个完整值）的三种定位形态，返回恒定是 RedisText，
 * 是真正的 sum type。
 *
 * **没有 Set / ZSet 变体，而且补不出来**：集合成员既是值又是定位符，要精确
 * 定位它得先有完整成员，而你正是因为它被截断了才要重取。这是 Redis 的数据模型，
 * 不是遗漏 —— 界面上要如实说出这个原因，不要只是把按钮禁用了事。
 * 两条都见 doc/backend/ipc-contract.md「完整值重取」。
 */
export type ValueRef =
  | { kind: 'string'; keyBase64: string }
  /** field 可以是任意字节，所以跟写入参数一样走 base64 */
  | { kind: 'hashField'; keyBase64: string; fieldBase64: string }
  | { kind: 'listIndex'; keyBase64: string; index: number }
  /**
   * Stream 字段按 entry 内**下标**定位：字段允许重名，按名字会取到第一个同名字段。
   * `fieldBase64` 只用来校验该位置的字段名，对不上报错；条目已不存在也报错，不回空值。
   */
  | { kind: 'streamField'; keyBase64: string; id: string; index: number; fieldBase64: string }
  /** JSON 字符串节点。目标已不是字符串报 `redis.json_node_changed`，不回空值 */
  | { kind: 'json'; keyBase64: string; path: JsonSegment[] }

/** 三种模式对应 PERSIST / EXPIRE / EXPIREAT，见 doc/frontend/ttl.md「三个模式直接对应三条命令」。 */
export type TtlMode = 'persist' | 'relative' | 'absolute'

/**
 * EXPIRE / EXPIREAT 的条件 flag。**Redis 7.0+**。
 *
 * 单 key 编辑用不上，批量必须有：没有条件的批量 TTL 会把范围内已经设好的
 * TTL 全部覆盖 —— 给 `cache:*` 补 TTL，会把里面本来设了 7 天的 key 全改成 1 天。
 * 见 doc/frontend/batch.md「条件 flag」。
 */
export type TtlCondition = 'nx' | 'xx' | 'gt' | 'lt'

export interface DatabaseInfo {
  index: number
  /** INFO keyspace 里见到的 key 数；该库为空时不出现，此处为 null */
  keys: number | null
}

export interface ServerMemory {
  used: string | null
  /** maxmemory 为 0 表示不限制，这时是 null 而不是 "0B" */
  max: string | null
}

/* ── 任务 ─────────────────────────────────────────────── */

export type TaskStatus = 'started' | 'progress' | 'completed' | 'cancelled' | 'failed'

export interface TaskStarted {
  taskId: string
}

export interface TaskStatusSnapshot {
  taskId: string
  connectionId: string
  connectionName: string
  taskType: string
  status: TaskStatus
  /**
   * 三个计数，每个任务把自己的语义映射上来（doc/backend/tasks.md「进度口径」）。
   * batch_ttl、export_keys、import_keys 有第三态，不单独成字段，
   * 由 processed - succeeded - failed 算出：批量 TTL 是「未变更」，导出 / 导入是「已跳过」。
   */
  processed: number
  succeeded: number
  failed: number
  total: number | null
  /**
   * 扫描类任务（search_keys / load_all_keys）的近似进度，0..1。
   * 后端由 SCAN 游标的反转二进制估算（doc/backend/tasks.md「扫描任务：只报命中数」），
   * 任务内单调不减；其余任务类型恒为 null，据此不显示百分比。
   * **显示时必须带「约」字**——用 formatApproxPercent，别自己拼。
   */
  estimatedProgress: number | null
  /**
   * 线上是 `notice` 的英文兜底；`src/api/` 交给调用方之前换成按 `notice` 渲染的当前语言句子
   * （`api/notices.ts`），调用方拿到的就是给人看的那句话。
   */
  message: string | null
  /** 完成摘要、失败原因、克隆进展。见 doc/backend/tasks.md「完成摘要与失败原因」。 */
  notice: TaskNotice | null
}

/** 任务快照上那句话的结构化形式，Rust `models::TaskNotice` 的镜像。前端按 `kind` 出句子。 */
export type TaskNotice =
  /** 任务失败。只带句子（code 与 args），不带 detail。 */
  | { kind: 'failed'; error: AppErrorPayload }
  /** 试算：命中多少个 key（批量删除、批量 TTL）。 */
  | { kind: 'matched'; keys: number }
  /** 批量 TTL 有未变更或失败时。 */
  | { kind: 'ttlApplied'; succeeded: number; unchanged: number; failed: number }
  /** 导出有跳过（key 已不在）或失败时。 */
  | { kind: 'exported'; succeeded: number; skipped: number; failed: number; firstFailure: TaskFailure | null }
  /** 导入 Key 有跳过（不覆盖、已存在）或失败时。 */
  | { kind: 'importedKeys'; succeeded: number; skipped: number; failed: number; firstFailure: TaskFailure | null }
  /** 导入命令文件有失败时。 */
  | { kind: 'importedCommands'; failed: number; firstFailure: TaskFailure | null }
  /** 位图分块计数有块失败，结果不完整。 */
  | { kind: 'bitCountIncomplete'; failed: number; chunks: number; firstFailure: TaskFailure | null }
  /** 克隆的进展，同 `CloneTaskSnapshot` 的同名字段。 */
  | { kind: 'clone'; phase: ClonePhase; bytes: number | null; error: AppErrorPayload | null }
  /** 取消克隆已获准，传输还没停下。 */
  | { kind: 'cloneCancelling' }

/** 第一条失败：在哪（导入的行号、位图计数的字节区间）、为什么。 */
export interface TaskFailure {
  line: number | null
  bytes: [number, number] | null
  reason: FailureReason
}

export type FailureReason =
  /** 外部原文（服务端回复、连接层错误），不翻译。 */
  | { kind: 'raw'; text: string }
  /** 我们自己判出的错误（行格式错、CLI 拦截）。 */
  | { kind: 'error'; error: AppErrorPayload }
  /** 命令文件里所在的事务块（MULTI）被拦下，这一行没有执行。 */
  | { kind: 'skippedInTransaction' }

export type TaskEventItem =
  | { type: 'clone'; snapshot: CloneTaskSnapshot }
  | {
      type: 'key'
      key: RedisText
      /**
       * SCAN 不带类型，扫描任务逐页 pipeline 一批 TYPE 补上 —— 与 KeyEntry
       * 同一契约（树的类型点依赖它，见 doc/backend/tasks.md「事件项带 keyType」）。
       * key 在 SCAN 与 TYPE 之间被删掉、或 TYPE 被 ACL 挡掉时为 null。
       */
      keyType: string | null
      /** 只在任务选项开了 withTtl 时才有；-1 = 永不过期。 */
      ttl: number | null
    }
  | { type: 'memory'; key: RedisText; size: number }
  | {
      type: 'monitor'
      timestamp: string
      database: number | null
      source: string | null
      args: string[]
      raw: string
    }
  | { type: 'pubSubMessage'; channel: string; pattern: string | null; message: string }
  | { type: 'file'; path: string }
  /** 位图全量计数（`bitcount` 任务）的结果，只在完成事件里出现。 */
  | { type: 'bitCount'; ones: number; bytes: number }

export interface TaskProgressEvent {
  taskId: string
  connectionId: string
  connectionName: string
  taskType: string
  status: TaskStatus
  processed: number
  succeeded: number
  failed: number
  total: number | null
  /** 同 TaskStatusSnapshot.estimatedProgress：0..1、单调不减、显示必须带「约」。 */
  estimatedProgress: number | null
  items: TaskEventItem[]
  /** 同 TaskStatusSnapshot：`src/api/` 换成按 `notice` 渲染的句子。 */
  message: string | null
  notice: TaskNotice | null
}

export interface KeyScanTaskOptions {
  pattern?: string | null
  count?: number | null
  /**
   * 与 scanKeys 的 withTtl 同义：每 key 再补一条 TTL，成本翻倍，
   * 由「外观 → Key 树 → 显示 TTL 标记」决定。缺省不取。
   */
  withTtl?: boolean | null
}

export interface BatchDeleteTaskOptions {
  /** 勾选来的显式列表，每个 key 是原始字节的 base64 */
  keysBase64: string[]
  patterns: string[]
  /**
   * 只扫不删，用于试算。走**完全相同**的扫描与分块路径，只是不发 DEL。
   * 模式的命中数在 SCAN 之前谁也不知道，而删除不可撤销 ——
   * 试算的全部价值就在于「试算出来的数字就是真会删的数字」。
   */
  dryRun?: boolean | null
  count?: number | null
}

/**
 * 批量设置 TTL。`keys` 与 `patterns` 对应界面上的两种作用范围
 * （勾选的显式列表 / 匹配模式），与 BatchDeleteTaskOptions 同构。
 */
export interface BatchTtlTaskOptions {
  /** 勾选来的显式列表，每个 key 是原始字节的 base64 */
  keysBase64: string[]
  patterns: string[]
  mode: TtlMode
  /** relative 是秒数、absolute 是 unix 时间戳；persist 时为 null */
  value?: number | null
  condition?: TtlCondition | null
  /**
   * 只扫不改，用于试算。走**完全相同**的扫描与分块路径，只是不发写命令。
   * 试算的全部价值就在于「试算出来的数字就是真会改的数字」。
   */
  dryRun?: boolean | null
  count?: number | null
}

export interface MemoryAnalysisTaskOptions {
  pattern?: string | null
  count?: number | null
  minSize?: number | null
  maxResults?: number | null
}

export type SubscriptionKind = 'subscribe' | 'psubscribe'

export interface SubscriptionTaskOptions {
  kind: SubscriptionKind
  channels: string[]
  patterns: string[]
}

/**
 * 导出 Key（DUMP + PTTL 写成 CSV）。`keys` 与 `patterns` 是两种作用范围
 * （勾选的显式列表 / 匹配模式），与 BatchDeleteTaskOptions 同构：模式原样使用、
 * 空模式丢弃，两者都为空时后端拒绝启动。见 doc/backend/tasks.md「导出」。
 */
export interface ExportKeysTaskOptions {
  /** 勾选来的显式列表，每个 key 是原始字节的 base64；模式扫回来的同样按原始字节导出。 */
  keysBase64: string[]
  patterns: string[]
  outputPath: string
  /** SCAN 的 COUNT，缺省同批量任务。 */
  count?: number | null
}

/** 导入 Key（逐行 RESTORE）。见 doc/backend/tasks.md「导入 Key」。 */
export interface ImportKeysTaskOptions {
  filePath: string
  /**
   * 目标已存在时是否覆盖（RESTORE … REPLACE）。缺省 false：已存在的 key 不动，
   * 记为「已跳过」而不是失败。
   */
  replace?: boolean
}

/* ── 连接状态事件 ─────────────────────────────────────── */

export type ConnectionStatus = 'connecting' | 'ready' | 'failed' | 'closed'

export interface ConnectionStatusEvent {
  connectionId: string | null
  connectionKey: string | null
  connectionName: string
  status: ConnectionStatus
  /** `failed` 时打开连接的那个错误，同 `openConnection` 的 reject 值。 */
  error: AppErrorPayload | null
}

export interface CommandLogEvent {
  connectionId: string
  connectionName: string
  command: string
  args: string
  elapsedMs: number
  status: string
}

/* ── 原生能力 ─────────────────────────────────────────── */

export interface WindowState {
  isMaximized: boolean
  isMinimized: boolean
  isVisible: boolean
  scaleFactor: number
}

export interface UpdateCheckOptions {
  endpoint?: string | null
  currentVersion?: string | null
}

export type UpdateCheckStatus = 'available' | 'notAvailable' | 'failed' | 'notConfigured'

/** `failed` 的两种原因：更新信息里没有版本号、版本号读不懂。 */
export type UpdateCheckFailure = 'missingVersion' | 'invalidVersion'

export interface UpdateCheckResult {
  status: UpdateCheckStatus
  currentVersion: string
  latestVersion: string | null
  releaseUrl: string | null
  failure: UpdateCheckFailure | null
  /**
   * 线上是英文兜底；`api/native.ts` 的 `checkUpdate` 换成按 `status` 与 `failure` 出的说明，
   * 没有要补充的（标题已经说清）时为 null。
   */
  message: string | null
}

export interface ProtoFile {
  path: string
  name: string
  content: string
}

/* ── 编解码器 ─────────────────────────────────────────── */

export const CODEC_NAMES = [
  'gzip',
  'deflate',
  'deflateRaw',
  'brotli',
  'msgpack',
  'pickle',
  'javaSerialize',
  'phpSerialize',
  'protobuf',
] as const
export type CodecName = (typeof CODEC_NAMES)[number]

/**
 * 三档能力，对应 codec_support_matrix()：
 *   rustRoundTrip     — Rust 侧可解可编，四种压缩算法
 *   rendererRoundTrip — 需要渲染进程参与，可解可编
 *   readonly          — 只能解，不能编回去（pickle / Java 序列化）
 */
export type CodecConclusion =
  | 'rustRoundTrip'
  | 'rendererRoundTrip'
  | 'readonly'
  | 'deferredUnsupported'

export interface CodecDecodeOptions {
  codec: CodecName
  inputBase64: string
}

/** 输入是 base64 字节而不是文本，与 decode 对称 —— msgpack 编完再 gzip 时，
 *  中间那一步的产物是二进制。 */
export interface CodecEncodeOptions {
  codec: CodecName
  inputBase64: string
}

export interface CodecDetectOptions {
  inputBase64: string
  candidates: CodecName[]
}

/**
 * 解码产物是字节不是文本：gzip 里可能裹着 msgpack，转成文本链式解码就走不通。
 * 见 doc/backend/codec.md「归属切分」。
 */
export interface CodecDecodeResult {
  value: RedisText
}

export interface CodecEncodeResult {
  outputBase64: string
}

export interface CodecDetectResult {
  codec: CodecName | null
}

/* ── 外部格式化器 ─────────────────────────────────────── */

export interface FormatterRunOptions {
  command: string
  params?: string | null
  valueBase64: string
  key?: string | null
  field?: string | null
  score?: string | null
  member?: string | null
  timeoutMs?: number | null
  maxOutputBytes?: number | null
  workingDir?: string | null
  /** Windows 上 .bat / .cmd 会被后端直接拒绝，与本开关无关。 */
  allowShell?: boolean | null
}

export interface FormatterRunResult {
  stdout: string
  stderr: string
  statusCode: number | null
  timedOut: boolean
  truncated: boolean
  previewCommand: string
}
/** 初始内容有类型语义；所有字符串值与成员传原始字节的 base64。 */
export type CreateKeyValue =
  | { type: 'string'; valueBase64: string }
  | { type: 'hash'; fields: { fieldBase64: string; valueBase64: string }[] }
  | { type: 'list'; elementsBase64: string[] }
  | { type: 'set'; membersBase64: string[] }
  | { type: 'zset'; members: { valueBase64: string; score: string }[] }
  | { type: 'stream'; fields: { fieldBase64: string; valueBase64: string }[] }

export type KeyExpiry =
  | { mode: 'persist' | 'preserve' }
  | { mode: 'relative' | 'absolute'; milliseconds: number }

export interface KeyWriteResult {
  keyType: string
}
export type ClonePhase = 'queued' | 'connecting' | 'reading' | 'restoring' | 'completed' | 'cancelled' | 'failed' | 'uncertain'
export interface CloneTaskSnapshot {
  taskId: string
  sourceConnectionId: string
  targetConnectionId: string
  sourceName: string
  targetName: string
  sourceKey: RedisText
  targetKey: RedisText
  phase: ClonePhase
  bytes: number | null
  keyType: string | null
  /** `error.code` 的简写，前端按它判「目标已存在」。 */
  errorCode: string | null
  /** `failed` / `uncertain` 时的那个错误；其余阶段为 null。 */
  error: AppErrorPayload | null
  /**
   * 线上是英文兜底；`src/api/` 换成按 `phase`（`reading` 再看 `bytes`）与 `error` 渲染的句子。
   * 见 doc/backend/key-write.md「克隆的阶段」。
   */
  message: string
}

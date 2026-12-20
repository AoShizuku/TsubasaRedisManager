//! 后端全部错误 code 的唯一登记处。见 doc/backend/ipc-contract.md「错误」。
//!
//! 界面上的句子由前端按 code 从词典取（`src/i18n/*/errors.ts`），`AppErrorPayload.args` 填句子里的空。
//! `src/types/ipc.ts` 的 `ErrorArgsByCode` 是这张表的手工镜像，并登记每个 code 的 args 形状；
//! 新增或改名两边一起改，`every_code_is_mirrored_in_ipc_ts` 兜底。
//!
//! 每个 code 带一句英文兜底，就是 `AppErrorPayload.message`：前端认不出的 code 显示它，日志里也用它。
//! **已有的 code 不改名**：前端按其中一些分支（`redis.key_exists`、`redis.stream_*`、
//! `redis.capability_unsupported` …），改名不会编译出错，只会悄悄走错分支。

macro_rules! error_codes {
    ($( $(#[$meta:meta])* $name:ident = $code:literal => $fallback:literal, )*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ErrorCode {
            $( $(#[$meta])* $name, )*
        }

        impl ErrorCode {
            pub const ALL: &'static [ErrorCode] = &[$(ErrorCode::$name,)*];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(ErrorCode::$name => $code,)*
                }
            }

            /// 英文兜底句。
            pub const fn fallback(self) -> &'static str {
                match self {
                    $(ErrorCode::$name => $fallback,)*
                }
            }
        }
    };
}

error_codes! {
    /* ── 连接与命令：detail 是外部原文 ─────────────────── */
    /// 内部不变量被破坏（连接计划与配置对不上）。用户能触发的配置问题走 `config.*`。
    ConnectionConfigInvalid = "redis.connection_config_invalid" => "Connection configuration is invalid",
    ConnectionFailed = "redis.connection_failed" => "Connection failed",
    TlsFailed = "redis.tls_failed" => "TLS connection failed",
    ClusterFailed = "redis.cluster_failed" => "Cluster connection failed",
    SentinelFailed = "redis.sentinel_failed" => "Sentinel connection failed",
    CommandFailed = "redis.command_failed" => "Redis command failed",
    /// args: `command`（认不出被拒的命令时没有）。
    PermissionDenied = "redis.permission_denied" => "Permission denied",
    /// args: `capability`，加上 `CapabilityReason` 的字段（`kind` …）；运行时降级只有 `capability`。
    CapabilityUnsupported = "redis.capability_unsupported" => "The server does not support this operation",
    ConnectionNotFound = "redis.connection_not_found" => "Connection is closed",
    /// detail 是命令名。
    ReadonlyWriteRejected = "redis.readonly_write_rejected" => "Write commands are not allowed in a read-only session",
    /// args: `command`、`rule`、`limitSecs`（只有两种等待上限有）。
    CliCommandRejected = "redis.cli_command_rejected" => "Command was rejected because it would affect the whole session",
    InvalidCommand = "redis.invalid_command" => "Invalid command",
    InvalidKey = "redis.invalid_key" => "Invalid key",
    NativeFailed = "native.failed" => "Native operation failed",
    TaskNotFound = "redis.task_not_found" => "Task was not found",
    TaskCancelled = "redis.task_cancelled" => "Task was cancelled",
    TaskFailed = "redis.task_failed" => "Task failed",
    TaskInvalidRequest = "redis.task_invalid_request" => "Task request is invalid",

    /* ── 连接配置 ─────────────────────────────────────── */
    ConfigHostRequired = "config.host_required" => "Redis host is required",
    ConfigClusterWithSentinel = "config.cluster_with_sentinel" => "Cluster and Sentinel cannot be enabled together",
    ConfigSentinelMasterRequired = "config.sentinel_master_required" => "Sentinel master name is required",
    ConfigSshHostRequired = "config.ssh_host_required" => "SSH host and username are required",
    ConfigSshAuthRequired = "config.ssh_auth_required" => "SSH password or private key is required",
    ConfigTlsKeyPair = "config.tls_key_pair" => "TLS client certificate and key must be configured together",
    /// args: `file`（`ca` / `cert` / `key`）、`path`。
    TlsFileUnreadable = "tls.file_unreadable" => "Failed to read a TLS file",
    /// args: `host`、`port`、`seconds`。
    SshConnectTimeout = "ssh.connect_timeout" => "Timed out connecting to the SSH server",
    /// args: `host`、`port`。
    SshConnectFailed = "ssh.connect_failed" => "Failed to connect to the SSH server",
    /// args: `method`（`password` / `publicKey`）、`seconds`。
    SshAuthTimeout = "ssh.auth_timeout" => "SSH authentication timed out",
    /// args: `method`。
    SshAuthFailed = "ssh.auth_failed" => "SSH authentication failed",
    /// args: `path`。
    SshKeyUnreadable = "ssh.key_unreadable" => "Failed to load the SSH private key",
    SshAuthRejected = "ssh.auth_rejected" => "The SSH server rejected the authentication",
    SshListenerFailed = "ssh.listener_failed" => "Failed to open a local port for the SSH tunnel",
    /// args: `address`。
    ClusterInvalidNodeAddress = "cluster.invalid_node_address" => "Invalid cluster node address",
    ClusterNoHealthyMasters = "cluster.no_healthy_masters" => "No healthy cluster masters found for the SSH tunnel",
    SentinelMasterNotReturned = "sentinel.master_not_returned" => "Sentinel did not return a master address",
    /// Monitor、订阅、有界阻塞命令要开一条独立连接，集群会话开不了。
    DedicatedClusterUnsupported = "redis.dedicated_cluster_unsupported" => "Not available on cluster connections",
    /// 同上，设了 TLS servername 的连接开不了。
    DedicatedServernameUnsupported = "redis.dedicated_servername_unsupported" => "Not available when a TLS server name is set",

    /* ── TTL 与 key 名 ────────────────────────────────── */
    TtlRelativeTooShort = "ttl.relative_too_short" => "The TTL must be at least one second",
    TtlAbsoluteInPast = "ttl.absolute_in_past" => "The expiry time must be in the future",
    TtlFieldTooFar = "ttl.field_too_far" => "A field cannot expire later than the year 9999",
    KeyNameEmpty = "key.name_empty" => "The new key name cannot be empty",

    /* ── 导入的行格式 ─────────────────────────────────── */
    ImportCsvColumnCount = "import.csv_column_count" => "The line does not have 3 columns",
    ImportCsvInvalidKey = "import.csv_invalid_key" => "The key column is not valid hex",
    ImportCsvInvalidPayload = "import.csv_invalid_payload" => "The payload column is not valid hex",
    ImportCsvInvalidTtl = "import.csv_invalid_ttl" => "The TTL column is not valid",

    /* ── 新建与克隆（`key_write.rs`、`clone_task.rs`）──── */
    KeyExists = "redis.key_exists" => "The target key already exists",
    KeySourceMissing = "redis.key_source_missing" => "The source key no longer exists",
    KeySourceExpired = "redis.key_source_expired" => "The source key has expired",
    KeyInvalidExpiry = "redis.key_invalid_expiry" => "Invalid expiry",
    KeyExpiryInPast = "redis.key_expiry_in_past" => "The expiry must be later than the server time",
    /// args: `limitMib`。
    KeyTooLarge = "redis.key_too_large" => "The key is too large to clone",
    /// args: `limitMib`。
    KeyInitialTooLarge = "redis.key_initial_too_large" => "The initial content is too large",
    KeyInvalidBase64 = "redis.key_invalid_base64" => "Invalid Base64 content",
    /// args: `max`。
    KeyRowCount = "redis.key_row_count" => "Invalid number of rows",
    KeyDuplicateField = "redis.key_duplicate_field" => "Duplicate field",
    KeyDuplicateMember = "redis.key_duplicate_member" => "Duplicate member",
    KeyInvalidScore = "redis.key_invalid_score" => "The score must be a number",
    KeyScoreNan = "redis.key_score_nan" => "The score cannot be NaN",
    KeyReadTimeout = "redis.key_read_timeout" => "Timed out while reading; the target was not written",
    KeyUnavailable = "redis.key_unavailable" => "The transfer queue is closed",
    KeyUnsupported = "redis.key_unsupported" => "The target server does not support RESTORE",
    /// 克隆阶段据它与 `KeyOutcomeInterrupted` 判「结果待确认」。
    KeyOutcomeUnknown = "redis.key_outcome_unknown" => "The target write timed out; the result is unknown",
    KeyOutcomeInterrupted = "redis.key_outcome_interrupted" => "The target write was interrupted; the result is unknown",
    KeyIncompatible = "redis.key_incompatible" => "The target cannot restore this serialization format",
    KeyInvalidTarget = "redis.key_invalid_target" => "The source and target keys are the same",
    CloneCommitting = "redis.clone_committing" => "The target write has started and cannot be cancelled",

    /* ── 按能力选写法、无路可走时的拒绝：cause 是 `scripting` 的能力错误 ── */
    StringKeepTtlUnavailable = "redis.string_keep_ttl_unavailable" => "Cannot save without clearing the TTL",
    HashTtlWriteUnavailable = "redis.hash_ttl_write_unavailable" => "Cannot write the field and its TTL atomically",
    HashKeepTtlUnavailable = "redis.hash_keep_ttl_unavailable" => "Cannot save without clearing the field TTL",
    HashRenameUnavailable = "redis.hash_rename_unavailable" => "Cannot rename without clearing the field TTL",

    /* ── Stream（`values/stream*.rs`）─────────────────── */
    /// args: `what`（`pending` / `autoclaim`）、`max`、`count`。
    StreamInvalidCount = "redis.stream_invalid_count" => "Invalid count",
    /// args: `form`（`add` / `entry` / `groupPosition` / `autoclaimStart`）、`id`。
    StreamInvalidId = "redis.stream_invalid_id" => "Invalid stream ID",
    /// args: `max`。
    StreamInvalidFields = "redis.stream_invalid_fields" => "Invalid number of fields",
    /// args: `limitMib`。
    StreamTooLarge = "redis.stream_too_large" => "The entry is too large",
    StreamIdTooSmall = "redis.stream_id_too_small" => "The ID must be greater than the stream's top ID",
    StreamIdZero = "redis.stream_id_zero" => "The ID must be greater than 0-0",
    /// args: `operation`（`delete` / `ack` / `claim` / `nack` / `ackDelete`）、`max`、`count`。
    StreamTooManyIds = "redis.stream_too_many_ids" => "Too many IDs",
    /// args: `strategy`（`maxLen` / `minId`）、`threshold`。
    StreamInvalidThreshold = "redis.stream_invalid_threshold" => "Invalid trim threshold",
    StreamInvalidConsumer = "redis.stream_invalid_consumer" => "The consumer name cannot be empty",
    StreamInvalidGroup = "redis.stream_invalid_group" => "The consumer group name cannot be empty",
    StreamNoGroup = "redis.stream_no_group" => "The consumer group does not exist",
    StreamGroupExists = "redis.stream_group_exists" => "A consumer group with this name already exists",
    StreamKeyMissing = "redis.stream_key_missing" => "The stream no longer exists",
    /// 中途失败一族：args 是已确认的部分，cause 是原错误。前端按 `_partial` 后缀认。
    /// args: `deleted`。
    StreamDeletePartial = "redis.stream_delete_partial" => "Delete stopped partway",
    /// args: `acked`。
    StreamAckPartial = "redis.stream_ack_partial" => "Acknowledge stopped partway",
    /// args: `claimed`。
    StreamClaimPartial = "redis.stream_claim_partial" => "Claim stopped partway",
    /// args: `claimed`、`cleaned`。
    StreamAutoclaimPartial = "redis.stream_autoclaim_partial" => "Auto-claim stopped partway",
    /// args: `released`。
    StreamNackPartial = "redis.stream_nack_partial" => "Release stopped partway",
    /// 第一块就超时或断线：一条都确认不了，可能已经释放了。cause 是原错误。
    StreamNackOutcomeUnknown = "redis.stream_nack_outcome_unknown" => "The release result is unknown",
    /// args: `processed`、`deleted`。
    StreamAckDeletePartial = "redis.stream_ack_delete_partial" => "Acknowledge and delete stopped partway",
    /// args: `processed`、`deleted`。
    StreamDeleteExPartial = "redis.stream_delete_ex_partial" => "Delete stopped partway",
    StreamEntryMissing = "redis.stream_entry_missing" => "The entry no longer exists",
    StreamFieldMissing = "redis.stream_field_missing" => "The entry no longer has a field at this position",
    StreamFieldMismatch = "redis.stream_field_mismatch" => "The field at this position has a different name",

    /* ── JSON（`json.rs`）─────────────────────────────── */
    /// key 已不存在或已不是 JSON（每一批第一格的 `TYPE key`）。查看器据此发 `vanished`。
    JsonKeyChanged = "redis.json_key_changed" => "The key no longer exists or is no longer JSON",
    /// 目标路径或窗口的父路径已不存在。
    JsonPathMissing = "redis.json_path_missing" => "The JSON path no longer exists",
    /// 路径还在，但节点已不是要求的种类（展开的对象变成了数组、完整值的目标不再是字符串……）。
    JsonNodeChanged = "redis.json_node_changed" => "The JSON node is now a different type",
    /// 以单个路径为目标的请求（单个节点、字段名单、窗口的父节点、完整值），路径被服务端拒绝（复核过 key 还是 JSON），
    /// 或路径上有拼不得的名字（`json::name_quote`：带 `\`、两种引号都有、首尾是空白……）。
    JsonPathUnaddressable = "redis.json_path_unaddressable" => "The server cannot address this JSON path",
    /// 字段名单过 IPC 的载荷（序列化后的字节数）超过 `json::OBJECT_KEYS_PAYLOAD_LIMIT`。args: `limitMib`。
    JsonKeysTooLarge = "redis.json_keys_too_large" => "The field list is too large to list",
    /// 新增字段时名字已被占用（`JSON.SET … NX` 没写进去，回读看到目标已在）。
    JsonPathExists = "redis.json_path_exists" => "A field with this name already exists",
    /// 节点的 JSON 文本超过 `FULL_VALUE_LIMIT`，不发给前端（截断的 JSON 不是 JSON）。args: `limitMib`。
    JsonTextTooLarge = "redis.json_text_too_large" => "The JSON text is too large to open",
    /// 要写入的值校验不过（`json_input::validate`）。args: `reason`（`syntax` / `duplicateKey` / `notUtf8`），
    /// `line`（从 1 起，按 `\n` 分行）/ `column`（行内的 UTF-8 字节序号，从 1 起；`notUtf8` 时都没有），
    /// `name`（`duplicateKey` 时是重复的键，位置指向它第二次出现的开引号）。
    JsonInvalid = "redis.json_invalid" => "The value is not a single valid JSON value",
    /// 服务端回 nil 或错误，回读也判不出原因（`json::write_failure`）。detail 是写命令的原始回复。
    JsonNotWritten = "redis.json_not_written" => "The server did not write the value",
    /// `scripting` 不可用，不能整份写回根路径。cause 是 `scripting` 的能力错误，口径同 `StringKeepTtlUnavailable`。
    JsonRootWriteUnavailable = "redis.json_root_write_unavailable" => "Cannot write the whole document without clearing the TTL",

    /* ── 格式化器 ─────────────────────────────────────── */
    FormatterCommandMissing = "formatter.command_missing" => "Formatter command is missing",
    FormatterCommandNotPath = "formatter.command_not_path" => "Formatter command must be an executable path",
    FormatterShellNotFound = "formatter.shell_not_found" => "System command shell could not be found",
    /// args: `lookup`（`file`：填的路径不是文件 / `path`：`PATH` 里没有）、`platform`（`windows` / `macos` / `linux`）。
    /// detail 是填的命令。
    FormatterExecutableNotFound = "formatter.executable_not_found" => "Formatter executable could not be found",
    FormatterBatchNeedsShell = "formatter.batch_needs_shell" => "Windows batch files require shell execution",
    FormatterInvalidValue = "formatter.invalid_value" => "Formatter value is not valid Base64",
    FormatterTemplateInvalid = "formatter.template_invalid" => "Formatter params template could not be parsed",
    FormatterIoFailed = "formatter.io_failed" => "Formatter I/O failed",
    FormatterSpawnFailed = "formatter.spawn_failed" => "Formatter command could not be started",
    FormatterWorkingDirInvalid = "formatter.working_dir_invalid" => "Formatter working directory is invalid",

    /* ── 编解码器 ─────────────────────────────────────── */
    CodecUnsupported = "codec.unsupported" => "Codec is not supported by the backend",
    CodecEncodeFailed = "codec.encode_failed" => "Codec encode failed",
    CodecDecodeFailed = "codec.decode_failed" => "Codec decode failed",
    CodecPayloadTooLarge = "codec.payload_too_large" => "Codec payload is too large",

    /* ── 连接配置的存储 ───────────────────────────────── */
    ConnectionStoreNotFound = "connection_store.not_found" => "Connection was not found",
    ConnectionStoreLoadFailed = "connection_store.load_failed" => "Failed to load connections",
    ConnectionStoreSaveFailed = "connection_store.save_failed" => "Failed to save connections",
    /// args: `backend`（`windows` / `macos` / `secret-service`）。
    ConnectionStoreSecretUnavailable = "connection_store.secret_unavailable" => "Connection secret storage is unavailable",
    /// args: `field`（`redisAuth` / `sshPassword` / `sshPassphrase` / `sentinelNodePassword`）。
    ConnectionStoreSecretMissing = "connection_store.secret_missing" => "A saved connection secret is missing from the system keychain",
    ConnectionStoreSecretReadFailed = "connection_store.secret_read_failed" => "Connection secret could not be read",
    ConnectionStoreSecretWriteFailed = "connection_store.secret_write_failed" => "Connection secret could not be saved",
    ConnectionStoreSecretDeleteFailed = "connection_store.secret_delete_failed" => "Connection secret could not be deleted",
}

#[cfg(test)]
mod tests {
    use super::ErrorCode;
    use std::collections::HashSet;

    #[test]
    fn codes_are_unique() {
        let mut seen = HashSet::new();
        for code in ErrorCode::ALL {
            assert!(
                seen.insert(code.as_str()),
                "duplicate code {}",
                code.as_str()
            );
        }
    }

    /// `ipc.ts` 是手工镜像：少登记一个，前端就只能显示英文兜底。
    #[test]
    fn every_code_is_mirrored_in_ipc_ts() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/types/ipc.ts");
        let ipc = std::fs::read_to_string(path).expect("src/types/ipc.ts is readable");
        for code in ErrorCode::ALL {
            assert!(
                ipc.contains(&format!("'{}':", code.as_str())),
                "{} is missing from ErrorArgsByCode in src/types/ipc.ts",
                code.as_str()
            );
        }
    }
}

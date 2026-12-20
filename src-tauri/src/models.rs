use serde::{Deserialize, Serialize};

use crate::error::AppErrorPayload;
use crate::services::credential_store::SecretField;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionConfig {
    pub host: String,
    pub port: u16,
    pub auth: Option<String>,
    pub username: Option<String>,
    pub db: Option<i64>,
    pub name: Option<String>,
    pub separator: Option<String>,
    pub connection_read_only: Option<bool>,
    pub cluster: Option<bool>,
    pub ssl_options: Option<SslOptions>,
    pub ssh_options: Option<SshOptions>,
    pub sentinel_options: Option<SentinelOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SslOptions {
    pub key: Option<String>,
    pub cert: Option<String>,
    pub ca: Option<String>,
    pub servername: Option<String>,
    pub insecure: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SshOptions {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub privatekey: Option<String>,
    pub privatekeybookmark: Option<String>,
    pub passphrase: Option<String>,
    pub timeout: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SentinelOptions {
    pub master_name: String,
    pub node_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSummary {
    pub key: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub ssh_host: Option<String>,
    pub ssh_port: Option<u16>,
    pub ssh_username: Option<String>,
    pub sentinel_master_name: Option<String>,
    pub order: Option<i64>,
    pub color: Option<String>,
    pub cluster: bool,
    pub readonly: bool,
    pub ssh_enabled: bool,
    pub tls_enabled: bool,
    pub sentinel_enabled: bool,
    pub has_auth: bool,
    pub has_ssh_password: bool,
    pub has_ssh_passphrase: bool,
    pub has_sentinel_node_password: bool,
    pub has_tls_key: bool,
    pub has_tls_cert: bool,
    pub has_tls_ca: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionEditDraft {
    pub key: Option<String>,
    pub name: Option<String>,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub db: Option<i64>,
    pub separator: Option<String>,
    pub connection_read_only: Option<bool>,
    pub cluster: Option<bool>,
    pub color: Option<String>,
    pub order: Option<i64>,
    pub auth: Option<String>,
    pub ssl_options: Option<SslOptions>,
    pub ssh_options: Option<ConnectionStoreSshDraft>,
    pub sentinel_options: Option<ConnectionStoreSentinelDraft>,
    pub has_auth: bool,
    pub has_ssh_password: bool,
    pub has_ssh_passphrase: bool,
    pub has_sentinel_node_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSaveDraft {
    pub key: Option<String>,
    pub name: Option<String>,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub db: Option<i64>,
    pub separator: Option<String>,
    pub connection_read_only: Option<bool>,
    pub cluster: Option<bool>,
    pub color: Option<String>,
    pub order: Option<i64>,
    pub auth: Option<String>,
    pub clear_auth: Option<bool>,
    pub ssl_options: Option<SslOptions>,
    pub ssh_options: Option<ConnectionStoreSshDraft>,
    pub sentinel_options: Option<ConnectionStoreSentinelDraft>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStoreSshDraft {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub clear_password: Option<bool>,
    pub privatekey: Option<String>,
    pub privatekeybookmark: Option<String>,
    pub passphrase: Option<String>,
    pub clear_passphrase: Option<bool>,
    pub timeout: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStoreSentinelDraft {
    pub master_name: String,
    pub node_password: Option<String>,
    pub clear_node_password: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSaveResult {
    pub summary: ConnectionSummary,
    pub unsaved_secrets: Vec<SecretField>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransientSecrets {
    #[serde(default)]
    pub redis_auth: Option<String>,
    #[serde(default)]
    pub ssh_password: Option<String>,
    #[serde(default)]
    pub ssh_passphrase: Option<String>,
    #[serde(default)]
    pub sentinel_node_password: Option<String>,
}

impl TransientSecrets {
    pub fn get(&self, field: SecretField) -> Option<&str> {
        let value = match field {
            SecretField::RedisAuth => self.redis_auth.as_deref(),
            SecretField::SshPassword => self.ssh_password.as_deref(),
            SecretField::SshPassphrase => self.ssh_passphrase.as_deref(),
            SecretField::SentinelNodePassword => self.sentinel_node_password.as_deref(),
        };
        value.filter(|value| !value.trim().is_empty())
    }

    pub fn set(&mut self, field: SecretField, value: Option<String>) {
        let slot = match field {
            SecretField::RedisAuth => &mut self.redis_auth,
            SecretField::SshPassword => &mut self.ssh_password,
            SecretField::SshPassphrase => &mut self.ssh_passphrase,
            SecretField::SentinelNodePassword => &mut self.sentinel_node_password,
        };
        *slot = value;
    }

    pub fn merge_from(&mut self, incoming: &TransientSecrets) {
        for field in SecretField::all() {
            if let Some(value) = incoming.get(field) {
                self.set(field, Some(value.to_string()));
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        SecretField::all()
            .into_iter()
            .all(|field| self.get(field).is_none())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionMigrationResult {
    pub migrated: Vec<String>,
    #[serde(default)]
    pub migrated_indexes: Vec<usize>,
    pub skipped: Vec<String>,
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionOpened {
    pub connection_id: String,
    pub connection_name: String,
    /// 这个会话的只读状态，与 `writable_runtime` 判的是同一个值。
    /// 前端据此禁用写入控件 —— 不要让它再从连接配置自己推断一遍，
    /// 那是两套判断，会话建立后配置改了就会漂移。
    pub readonly: bool,
    /// 这是什么实现、什么版本。界面展示一律用它（「Valkey 8.1.1」），不要写 `redis_version`。
    pub server: crate::services::capabilities::ServerIdentity,
    /// 建连时的能力判定。会话内可能被降级，变化经 `redis://capability-change` 推送。
    /// 见 doc/backend/capabilities.md。
    pub capabilities: crate::services::capabilities::Capabilities,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResult {
    pub command: String,
    pub value: RedisValue,
    pub elapsed_ms: u128,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandLogEvent {
    pub connection_id: String,
    pub connection_name: String,
    pub command: String,
    pub args: String,
    pub elapsed_ms: u128,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStatusEvent {
    pub connection_id: Option<String>,
    pub connection_key: Option<String>,
    pub connection_name: String,
    pub status: String,
    /// `failed` 时打开连接的那个错误，同 `redis_open_connection` 的 reject 值；前端按它出句子。
    pub error: Option<AppErrorPayload>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyListResult {
    pub keys: Vec<KeyEntry>,
    pub cursor: String,
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyEntry {
    /// key 是任意字节：合法 UTF-8 给 `text`，否则给 `base64`；`total_bytes` 恒为空。
    /// 见 `doc/backend/ipc-contract.md`「写入参数是字节」。
    pub key: RedisText,
    /// SCAN 本身不带类型，由后端在同一次往返里补一批 `TYPE`。
    /// key 在 SCAN 与 TYPE 之间被删掉时为 `None`。模块类型经 `key_type::normalize_key_type`
    /// 换成稳定 id（`ReJSON-RL` → `json`），没登记的原样透传。
    pub key_type: Option<String>,
    /// 只在请求方要了才有（每 key 多一条 `TTL`，成本翻倍）。
    /// 对应设置项「外观 → Key 树 → 显示 TTL 标记」。
    pub ttl: Option<i64>,
}

/// Key 元信息头需要的全部字段，一次拿回。
///
/// v0.1 的前端为此串行发 4~6 条命令（`useKeyMeta.ts`），每打开一个标签页跑一遍。
/// 这里两批 pipeline 就够：TYPE 决定了用哪个大小命令，所以必须先拿到它。
///
/// `size` / `encoding` / `memory` / `slot` 都是 `Option` —— 命令可能被 ACL 或
/// `rename-command` 拒掉、槽位只有集群才有。用类型表达"可能没有"，
/// 而不是让前端拿 try/catch 去兜。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyMeta {
    pub key: RedisText,
    /// key 不存在时为 `None`（`TYPE` 返回 `none`）。口径同 `KeyEntry::key_type`。
    pub key_type: Option<String>,
    /// `-1` 永不过期，`-2` key 不存在，其余为剩余秒数。
    pub ttl: i64,
    /// 元素数量。STRING 是字节数，其余是成员数。JSON 按根的种类：对象是字段数、
    /// 数组是项数、字符串是字节数，其他标量为 `None`。
    pub size: Option<u64>,
    /// 只有内建类型才有：模块类型的 `OBJECT ENCODING` 一律回 `raw`，不发。
    pub encoding: Option<String>,
    pub memory: Option<u64>,
    /// 只有集群才有槽位概念，单机下这一格不显示而不是显示 0。
    pub slot: Option<u16>,
    /// string 且带合法 `HYLL` 头时为 `Some` —— HyperLogLog 是 string 的
    /// **子形态**而不是第七种类型（`TYPE` 就返回 string），`key_type` 不动，
    /// 前端据此换用 HLL 查看器。识别只发生在打开 key 时，SCAN 不做。
    pub hll: Option<HllMeta>,
    /// `key_type` 是 `json` 且 `JSON.TYPE key $` 读得出来时为 `Some`；
    /// 那一格被 ACL 挡掉或改名时为 `None`，`size` 也随之为空。
    pub json: Option<JsonMeta>,
}

/// JSON 文档的元信息。见 `doc/backend/ipc-contract.md`「类型识别」。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonMeta {
    /// 根节点的种类。
    pub root: JsonKind,
    /// 打开时默认用哪种视图，见 `JsonMeta::new`。
    pub default_view: JsonView,
    /// 根节点「以文本打开」的预检。
    pub text: JsonTextBudget,
}

impl JsonMeta {
    /// 用元信息已经取到的 `MEMORY USAGE` 算默认视图与文本预检，不多发命令。
    ///
    /// `memory` 拿得到且不超过 `DEFAULT_VALUE_LIMIT`（STRING 自动打开时搬运的预算）才默认用文本；
    /// 拿不到（`MEMORY` 被挡或改名）就用树：宁可多点一下，也不在一份大文档上整份 `GET`。
    /// 默认视图每打开一次 key 就执行一次，所以不拿「加载完整值」的上限当门槛。
    pub(crate) fn new(root: JsonKind, memory: Option<u64>) -> Self {
        let text = JsonTextBudget::from_memory(memory);
        let default_view = match text.memory {
            Some(memory) if memory <= crate::services::redis_values::DEFAULT_VALUE_LIMIT as u64 => {
                JsonView::Text
            }
            _ => JsonView::Tree,
        };
        JsonMeta {
            root,
            default_view,
            text,
        }
    }
}

/// JSON 查看器的两种视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonView {
    Text,
    Tree,
}

/// 「以文本打开 / 编辑」的预检。见 doc/backend/json.md「文本」。
///
/// `memory` 是服务端的内存估计（根是 `MEMORY USAGE`，子树是 `JSON.DEBUG MEMORY`），和文本大小只是近似关系，
/// 所以这一道只用来不白搬一次大文档；权威的是取回之后按文本字节的复核（`redis.json_text_too_large`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonTextBudget {
    /// 拿不到为 `None`：被挡、改名、出错，或者回 0（Dragonfly 对标量的 `JSON.DEBUG MEMORY` 回 0）。
    pub memory: Option<u64>,
    /// 文本的上限字节数（`FULL_VALUE_LIMIT`）。
    pub limit: u64,
    /// `memory` 拿得到且超过 `limit`：入口置灰，不发 `GET`。
    pub blocked: bool,
}

impl JsonTextBudget {
    pub(crate) fn from_memory(memory: Option<u64>) -> Self {
        let memory = memory.filter(|memory| *memory > 0);
        let limit = crate::services::values::FULL_VALUE_LIMIT as u64;
        JsonTextBudget {
            memory,
            limit,
            blocked: memory.is_some_and(|memory| memory > limit),
        }
    }
}

/// JSON 节点的种类。
///
/// `JSON.TYPE` 的 `integer` 归并成 `number`：界面不区分两者。标量的种类以 `JSON.GET`
/// 回来的字面量为准，`JSON.TYPE` 只用来分容器与标量——Dragonfly 把超出 i64 的整数报成 string，
/// valkey-json 把 u64 最大值报成 number 而不是 integer。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonKind {
    Object,
    Array,
    String,
    Number,
    Boolean,
    Null,
}

impl JsonKind {
    /// `JSON.TYPE` 回的一个类型词。不认识的词是 `None`。
    pub(crate) fn from_type_name(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"object" => Self::Object,
            b"array" => Self::Array,
            b"string" => Self::String,
            b"integer" | b"number" => Self::Number,
            b"boolean" => Self::Boolean,
            b"null" => Self::Null,
            _ => return None,
        })
    }

    /// `JSON.TYPE key <只匹配一处的 $ 路径>` 的回复（pipeline 里的一格）。
    ///
    /// 实测形状：RESP2 下四家都是 `[t]`；RESP3 下 RedisJSON 与 Dragonfly 是 `[[t]]`，
    /// valkey-json 仍是 `[t]`。`t` 在 valkey-json 上是 simple string，其余是 bulk string。
    /// 旧式路径回裸的 `t`，一并接住。key 不存在（nil 或 RESP3 RedisJSON 的 `[nil]`）、
    /// 路径不存在（`[]`）、多处匹配、key 不是 JSON（错误格）都是 `None`。
    pub(crate) fn from_type_reply(cell: Option<&redis::Value>) -> Option<Self> {
        use crate::services::redis_values::{optional_bytes, single_path_match};
        Self::from_type_name(&optional_bytes(single_path_match(cell))?)
    }
}

/// HLL 子形态的元信息。见 `services/hll.rs` 与 `doc/backend/hll.md`。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HllMeta {
    /// "dense" | "sparse"，取自头部第 5 字节。
    pub encoding: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum RedisValue {
    Null,
    String(String),
    Integer(i64),
    Array(Vec<RedisValue>),
    Object(serde_json::Value),
}

/// 值的统一形状，语义化取值命令一律用它。
///
/// `RedisValue` 里 BulkString 是 UTF-8 就转 `String`、不是就转
/// `Object { type: "binary" }` —— 同一个字段两种形状，前端每处都要分支。
/// 而 gzip 的魔数是 `1f 8b`，压缩值必然非 UTF-8，所以那不是边缘情况。
/// 详见 `doc/backend/ipc-contract.md`「RedisText」。
///
/// `text` 与 `base64` 恰好有一个是 `Some`：字节是合法 UTF-8 时只给 `text`
/// （UTF-8 可无损还原字节，不必每个值都多传一份 base64），否则只给 `base64`。
/// 前端一律 `text ?? base64`，只在展示层分支，不在结构上分支。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RedisText {
    pub text: Option<String>,
    pub base64: Option<String>,
    /// 被截断时的原始总字节数，未截断为 `None`。
    /// 界面必须如实写出"显示前 N / 共 M"，不要默默给一个看起来完整的值。
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TaskStatus {
    Started,
    Progress,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskStarted {
    pub task_id: String,
}

// 不是 Eq：estimated_progress 是 f64。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskStatusSnapshot {
    pub task_id: String,
    pub connection_id: String,
    pub connection_name: String,
    pub task_type: String,
    pub status: TaskStatus,
    pub processed: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub total: Option<u64>,
    /// 扫描类任务（`search_keys` / `load_all_keys`）的近似进度，**0..=1**。
    /// 由 SCAN 游标的反转二进制估算（`task::ScanProgressEstimator`，
    /// `doc/backend/tasks.md`「扫描任务：只报命中数」），任务内单调不减；其余任务类型恒为
    /// `None`，前端据此不显示百分比。**显示时必须带「约」字** ——
    /// rehash 抖动、DBSIZE 脱节都会让它失真，这是文档的硬要求。
    pub estimated_progress: Option<f64>,
    /// `notice` 的英文兜底，日志用；界面上的句子由前端按 `notice` 出。
    pub message: Option<String>,
    pub notice: Option<TaskNotice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskProgressEvent {
    pub task_id: String,
    pub connection_id: String,
    pub connection_name: String,
    pub task_type: String,
    pub status: TaskStatus,
    pub processed: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub total: Option<u64>,
    /// 同 `TaskStatusSnapshot::estimated_progress`：0..=1、只有扫描类任务有、
    /// 单调不减、显示必须带「约」。
    pub estimated_progress: Option<f64>,
    pub items: Vec<TaskEventItem>,
    /// 同 `TaskStatusSnapshot`：英文兜底与结构化的那句话。
    pub message: Option<String>,
    pub notice: Option<TaskNotice>,
}

/// 任务快照上那句给人看的话：完成摘要、失败原因、克隆的进展。
/// 前端按 `kind` 出句子（`src/i18n/*/tasks.ts`），`fallback` 是它的英文兜底。
/// 见 doc/backend/tasks.md「完成摘要与失败原因」。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TaskNotice {
    /// 任务失败。只带句子不带 `detail`：命令文件导入时 detail 可能回显命令原文。
    Failed { error: AppErrorPayload },
    /// 试算：命中多少个 key（批量删除、批量 TTL）。
    Matched { keys: u64 },
    /// 批量 TTL 有未变更或失败时。「未变更」是第三态，见「进度口径」。
    TtlApplied {
        succeeded: u64,
        unchanged: u64,
        failed: u64,
    },
    /// 导出有跳过（key 已经不在了）或失败时。
    Exported {
        succeeded: u64,
        skipped: u64,
        failed: u64,
        first_failure: Option<TaskFailure>,
    },
    /// 导入 Key 有跳过（不覆盖、目标已存在）或失败时。
    ImportedKeys {
        succeeded: u64,
        skipped: u64,
        failed: u64,
        first_failure: Option<TaskFailure>,
    },
    /// 导入命令文件有失败时。
    ImportedCommands {
        failed: u64,
        first_failure: Option<TaskFailure>,
    },
    /// 位图分块计数有块失败，结果不完整。
    BitCountIncomplete {
        failed: u64,
        chunks: u64,
        first_failure: Option<TaskFailure>,
    },
    /// 克隆的进展，与 `CloneTaskSnapshot` 的同名字段一致。
    Clone {
        phase: ClonePhase,
        bytes: Option<u64>,
        error: Option<AppErrorPayload>,
    },
    /// 取消克隆已获准，传输还没停下。
    CloneCancelling,
}

/// 第一条失败：在哪、为什么。进完成摘要，后面的失败只计数。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskFailure {
    /// 导入：文件里的行号，从 1 起。
    pub line: Option<u64>,
    /// 位图计数：失败那一块的字节区间（含两端）。
    pub bytes: Option<[u64; 2]>,
    pub reason: FailureReason,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FailureReason {
    /// 外部原文：服务端的回复（`BUSYKEY …`、`ERR DUMP payload version or checksum are wrong`）
    /// 或连接层的错误。不翻译，截断到一行。
    Raw { text: String },
    /// 我们自己判出的错误（行格式错、CLI 拦截、命令无效）。命令文件里的不带 detail，不回显命令原文。
    Error { error: AppErrorPayload },
    /// 命令文件里所在的事务块（`MULTI`）被拦下，这一行没有执行。
    SkippedInTransaction,
}

impl FailureReason {
    fn fallback(&self) -> String {
        match self {
            FailureReason::Raw { text } => text.clone(),
            FailureReason::Error { error } => error.message.clone(),
            FailureReason::SkippedInTransaction => {
                "its transaction block (MULTI) was blocked, so this line did not run".into()
            }
        }
    }
}

impl TaskFailure {
    fn fallback(&self) -> String {
        let reason = self.reason.fallback();
        match (self.line, self.bytes) {
            (Some(line), _) => format!("line {line}: {reason}"),
            (None, Some([start, end])) => format!("bytes {start}-{end}: {reason}"),
            (None, None) => reason,
        }
    }
}

impl TaskNotice {
    /// 英文兜底：快照的 `message`。
    pub fn fallback(&self) -> String {
        let with_failure = |summary: String, failure: &Option<TaskFailure>| match failure {
            Some(failure) => format!("{summary}: {}", failure.fallback()),
            None => summary,
        };
        let parts = |items: &[(u64, &str)]| {
            items
                .iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, what)| format!("{n} {what}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self {
            TaskNotice::Failed { error } => error.message.clone(),
            TaskNotice::Matched { keys } => format!("Matched {keys} keys"),
            TaskNotice::TtlApplied {
                succeeded,
                unchanged,
                failed,
            } => format!(
                "Set {succeeded} keys, {}",
                parts(&[(*unchanged, "unchanged"), (*failed, "failed")])
            ),
            TaskNotice::Exported {
                succeeded,
                skipped,
                failed,
                first_failure,
            } => with_failure(
                format!(
                    "Exported {succeeded} keys, {}",
                    parts(&[(*skipped, "skipped (no longer exist)"), (*failed, "failed")])
                ),
                first_failure,
            ),
            TaskNotice::ImportedKeys {
                succeeded,
                skipped,
                failed,
                first_failure,
            } => with_failure(
                format!(
                    "Imported {succeeded} keys, {}",
                    parts(&[(*skipped, "skipped (already exist)"), (*failed, "failed")])
                ),
                first_failure,
            ),
            TaskNotice::ImportedCommands {
                failed,
                first_failure,
            } => with_failure(
                format!("Imported commands with {failed} failed commands"),
                first_failure,
            ),
            TaskNotice::BitCountIncomplete {
                failed,
                chunks,
                first_failure,
            } => with_failure(
                format!("{failed} of {chunks} chunks failed, the count is incomplete"),
                first_failure,
            ),
            TaskNotice::Clone {
                phase,
                bytes,
                error,
            } => match (phase, error) {
                (ClonePhase::Failed | ClonePhase::Uncertain, Some(error)) => error.message.clone(),
                _ => phase.fallback(bytes.is_some()).into(),
            },
            TaskNotice::CloneCancelling => {
                "Cancelling the clone; the target has not been written".into()
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TaskEventItem {
    Clone {
        snapshot: Box<CloneTaskSnapshot>,
    },
    #[serde(rename_all = "camelCase")]
    Key {
        key: RedisText,
        /// SCAN 本身不带类型，扫描任务逐页 pipeline 一批 `TYPE` 补上 ——
        /// 与取值路径 `redis_scan_keys` 的 `KeyEntry` 同一契约（树的类型点
        /// 依赖它，见 `doc/backend/tasks.md`「事件项带 keyType」）。
        /// key 在 SCAN 与 TYPE 之间被删掉、或 `TYPE` 被 ACL 挡掉时为 `None`。
        key_type: Option<String>,
        /// 只在任务选项开了 `withTtl` 才有；`-1` 永不过期。
        ttl: Option<i64>,
    },
    Memory {
        key: RedisText,
        size: u64,
    },
    Monitor {
        timestamp: String,
        database: Option<i64>,
        source: Option<String>,
        args: Vec<String>,
        raw: String,
    },
    PubSubMessage {
        channel: String,
        pattern: Option<String>,
        message: String,
    },
    File {
        path: String,
    },
    /// 位图全量计数（`bitcount` 任务）的结果，只在完成事件里出现。
    /// `bytes` 是启动时 `STRLEN` 定下、实际分块数过的长度。
    BitCount {
        ones: u64,
        bytes: u64,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ClonePhase {
    Queued,
    Connecting,
    Reading,
    Restoring,
    Completed,
    Cancelled,
    Failed,
    Uncertain,
}

impl ClonePhase {
    /// 阶段的英文兜底。`Reading` 读完快照（有了字节数）是另一句。
    pub fn fallback(self, snapshot_read: bool) -> &'static str {
        match self {
            ClonePhase::Queued => "Waiting for the transfer queue",
            ClonePhase::Connecting => "Connecting and checking the target",
            ClonePhase::Reading if snapshot_read => "Snapshot read; preparing to write the target",
            ClonePhase::Reading => "Reading the full snapshot",
            ClonePhase::Restoring => "Writing the target; waiting for the server to confirm",
            ClonePhase::Completed => "Key cloned",
            ClonePhase::Cancelled => "Clone cancelled; the target was not written",
            ClonePhase::Failed => "Clone failed",
            ClonePhase::Uncertain => "The clone result is unknown; check the target key",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CloneTaskSnapshot {
    pub task_id: String,
    pub source_connection_id: String,
    pub target_connection_id: String,
    pub source_name: String,
    pub target_name: String,
    pub source_key: RedisText,
    pub target_key: RedisText,
    pub phase: ClonePhase,
    pub bytes: Option<u64>,
    pub key_type: Option<String>,
    /// `error.code` 的简写，前端按它判「目标已存在」。
    pub error_code: Option<String>,
    /// `failed` / `uncertain` 时的那个错误；其余阶段为空。
    pub error: Option<AppErrorPayload>,
    /// 英文兜底；界面上的句子由前端按 `phase`（`reading` 再看 `bytes`）与 `error` 出。
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyScanTaskOptions {
    pub pattern: Option<String>,
    pub count: Option<usize>,
    /// 与取值路径 `redis_scan_keys` 的 `withTtl` 同义：每 key 再补一条 `TTL`，
    /// 成本翻倍，由前端按「外观 → Key 树 → 显示 TTL 标记」决定。缺省不取。
    pub with_ttl: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchDeleteTaskOptions {
    /// 勾选来的显式列表，每个 key 是原始字节的 base64。
    pub keys_base64: Vec<String>,
    pub patterns: Vec<String>,
    /// 只扫不删，用于试算。与 `BatchTtlTaskOptions::dry_run` 同构。
    ///
    /// 模式的命中数在 SCAN 之前谁也不知道，而删除是不可撤销的 ——
    /// 界面上出现的每个数量都必须是真的，所以试算走**完全相同**的
    /// 模式解析、扫描、分块路径，只是不发 `DEL`、只累加计数。
    /// 见 `doc/backend/tasks.md`「试算」。
    pub dry_run: Option<bool>,
    pub count: Option<usize>,
}

/// TTL 的三种模式，与 `doc/frontend/ttl.md`「三个模式直接对应三条命令」的 popover 一一对应。
///
/// 收敛成一个参数是因为它们是**同一个用户动作**的三种表达，而不是三件不同的事
/// —— 这也是包装厚度的上限，见 `doc/backend/ipc-contract.md`「一个用户动作一个命令」。
/// 单 key（`redis_set_key_ttl`）与批量（`batch_ttl` 任务）共用它。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TtlMode {
    /// `PERSIST key`
    Persist,
    /// `EXPIRE key <seconds>`
    Relative,
    /// `EXPIREAT key <unix-timestamp>`
    Absolute,
}

/// `EXPIRE` / `EXPIREAT` 的条件 flag。**Redis 7.0+**。
///
/// 单 key 编辑用不上，批量必须有：没有条件的批量 TTL 会把范围内已经设好的 TTL
/// 全部覆盖掉 —— 给 `cache:*` 补 TTL，会把里面本来设了 7 天的 key 全改成 1 天。
/// 见 `doc/frontend/batch.md`「条件 flag」。
///
/// 低版本服务端收到这些 flag 会直接报错，所以前端按能力 `expireConditions`
/// 决定是否放出这组选项，而不是等报错；`start_batch_ttl_task` 守同一条规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TtlCondition {
    /// 只给还没有 TTL 的 key 设 —— 补上漏设的那些
    Nx,
    /// 只给已经有 TTL 的 key 设
    Xx,
    /// 只在会延长时设 —— 续命，不误伤本来设得更长的
    Gt,
    /// 只在会缩短时设
    Lt,
}

/// 批量设置 TTL。
///
/// `keys` 与 `patterns` 对应界面上的两种作用范围（勾选的显式列表 / 匹配模式），
/// 与 `BatchDeleteTaskOptions` 同构。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchTtlTaskOptions {
    /// 勾选来的显式列表，每个 key 是原始字节的 base64。
    pub keys_base64: Vec<String>,
    pub patterns: Vec<String>,
    pub mode: TtlMode,
    /// `relative` 是秒数、`absolute` 是 unix 时间戳；`persist` 时为 `None`。
    pub value: Option<i64>,
    pub condition: Option<TtlCondition>,
    /// 只扫不改，用于试算。
    ///
    /// 走**完全相同**的模式解析、扫描、分块路径，只是不发写命令、只累加计数。
    /// 用另一条扫描路径去数一遍是错的：试算的全部价值就在于
    /// 「试算出来的数字就是真会改的数字」。见 `doc/backend/tasks.md`「试算」。
    pub dry_run: Option<bool>,
    pub count: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryAnalysisTaskOptions {
    pub pattern: Option<String>,
    pub count: Option<usize>,
    pub min_size: Option<u64>,
    pub max_results: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionTaskOptions {
    pub kind: SubscriptionKind,
    pub channels: Vec<String>,
    pub patterns: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SubscriptionKind {
    Subscribe,
    Psubscribe,
}

/// 导出 Key（`DUMP` + `PTTL` 写成 CSV）。
///
/// `keys` 与 `patterns` 是两种作用范围（勾选的显式列表 / 匹配模式），与
/// `BatchDeleteTaskOptions` 同构、走同一条模式路径：模式原样使用，空模式丢弃，
/// 两者都为空时拒绝启动。见 `doc/backend/tasks.md`「导出」。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportKeysTaskOptions {
    /// 勾选来的显式列表，每个 key 是原始字节的 base64；模式扫回来的同样按原始字节导出。
    /// 见 `doc/backend/ipc-contract.md`「写入参数是字节」。
    pub keys_base64: Vec<String>,
    pub patterns: Vec<String>,
    pub output_path: String,
    /// SCAN 的 COUNT，缺省同批量任务（`normalize_scan_count`）。
    pub count: Option<usize>,
}

/// 导入 Key（逐行 `RESTORE`）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportKeysTaskOptions {
    pub file_path: String,
    /// 目标已存在时是否覆盖（`RESTORE … REPLACE`）。缺省 `false`：默认值必须是不会丢数据的那一边。
    /// 不覆盖时已存在的 key 记为「已跳过」而不是失败，见 `doc/backend/tasks.md`「导入 Key」。
    #[serde(default)]
    pub replace: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    pub is_maximized: bool,
    pub is_minimized: bool,
    pub is_visible: bool,
    pub scale_factor: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckOptions {
    pub endpoint: Option<String>,
    pub current_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum UpdateCheckStatus {
    Available,
    NotAvailable,
    Failed,
    NotConfigured,
}

/// `failed` 的两种原因。
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum UpdateCheckFailure {
    /// 更新信息里没有版本号。
    MissingVersion,
    /// 更新信息里的版本号读不懂。
    InvalidVersion,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub status: UpdateCheckStatus,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_url: Option<String>,
    pub failure: Option<UpdateCheckFailure>,
    /// 英文兜底；界面上的说明由前端按 `status` 与 `failure` 出。
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProtoFile {
    pub path: String,
    pub name: String,
    pub content: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 前端按这个形状出句子（`ipc.ts` 的 `TaskNotice`），字段名对不上就只剩英文兜底。
    #[test]
    fn task_notices_serialize_in_the_shape_ipc_ts_mirrors() {
        let notice = TaskNotice::ImportedKeys {
            succeeded: 3,
            skipped: 1,
            failed: 1,
            first_failure: Some(TaskFailure {
                line: Some(7),
                bytes: None,
                reason: FailureReason::Raw {
                    text: "ERR DUMP payload version or checksum are wrong".into(),
                },
            }),
        };
        assert_eq!(
            serde_json::to_value(&notice).unwrap(),
            serde_json::json!({
                "kind": "importedKeys",
                "succeeded": 3,
                "skipped": 1,
                "failed": 1,
                "firstFailure": {
                    "line": 7,
                    "bytes": null,
                    "reason": {
                        "kind": "raw",
                        "text": "ERR DUMP payload version or checksum are wrong"
                    }
                }
            })
        );
        assert_eq!(
            serde_json::to_value(TaskNotice::BitCountIncomplete {
                failed: 1,
                chunks: 4,
                first_failure: Some(TaskFailure {
                    line: None,
                    bytes: Some([0, 1_048_575]),
                    reason: FailureReason::SkippedInTransaction,
                }),
            })
            .unwrap()["firstFailure"],
            serde_json::json!({
                "line": null,
                "bytes": [0, 1_048_575],
                "reason": { "kind": "skippedInTransaction" }
            })
        );
        assert_eq!(
            serde_json::to_value(TaskNotice::CloneCancelling).unwrap(),
            serde_json::json!({ "kind": "cloneCancelling" })
        );
    }

    #[test]
    fn json_kinds_serialize_lowercase_for_ipc_ts() {
        assert_eq!(
            serde_json::to_value(JsonMeta::new(JsonKind::Object, Some(1024))).unwrap(),
            serde_json::json!({
                "root": "object",
                "defaultView": "text",
                "text": { "memory": 1024, "limit": 8 * 1024 * 1024, "blocked": false }
            })
        );
        assert_eq!(
            serde_json::to_value(JsonKind::Boolean).unwrap(),
            serde_json::json!("boolean")
        );
    }

    #[test]
    fn json_default_view_and_text_budget_follow_memory_usage() {
        let small = 256 * 1024;
        let full = 8 * 1024 * 1024;
        for (memory, view, blocked, kept) in [
            // 不超过 STRING 自动打开的预算：文本
            (Some(1), JsonView::Text, false, Some(1)),
            (Some(small), JsonView::Text, false, Some(small)),
            // 超过它：树；文本入口还开着
            (Some(small + 1), JsonView::Tree, false, Some(small + 1)),
            (Some(full), JsonView::Tree, false, Some(full)),
            // 超过完整值上限：文本入口置灰
            (Some(full + 1), JsonView::Tree, true, Some(full + 1)),
            // 拿不到：树，文本入口不置灰（只靠取回之后的复核）
            (None, JsonView::Tree, false, None),
            // 0 视同拿不到
            (Some(0), JsonView::Tree, false, None),
        ] {
            let meta = JsonMeta::new(JsonKind::Array, memory);
            assert_eq!(meta.default_view, view, "{memory:?}");
            assert_eq!(
                meta.text,
                JsonTextBudget {
                    memory: kept,
                    limit: full,
                    blocked
                },
                "{memory:?}"
            );
        }
    }

    #[test]
    fn json_type_names_fold_integer_into_number() {
        assert_eq!(JsonKind::from_type_name(b"integer"), Some(JsonKind::Number));
        assert_eq!(JsonKind::from_type_name(b"number"), Some(JsonKind::Number));
        assert_eq!(JsonKind::from_type_name(b"null"), Some(JsonKind::Null));
        assert_eq!(JsonKind::from_type_name(b"Object"), None);
        assert_eq!(JsonKind::from_type_name(b""), None);
    }

    #[test]
    fn json_type_replies_are_read_in_every_observed_shape() {
        use redis::Value;
        let bulk = |text: &str| Value::BulkString(text.as_bytes().to_vec());
        // RESP2，RedisJSON 与 Dragonfly
        let resp2 = Value::Array(vec![bulk("object")]);
        assert_eq!(
            JsonKind::from_type_reply(Some(&resp2)),
            Some(JsonKind::Object)
        );
        // valkey-json：simple string，RESP2 与 RESP3 同形
        let valkey = Value::Array(vec![Value::SimpleString("array".into())]);
        assert_eq!(
            JsonKind::from_type_reply(Some(&valkey)),
            Some(JsonKind::Array)
        );
        // RESP3，RedisJSON 与 Dragonfly 多包一层
        let resp3 = Value::Array(vec![Value::Array(vec![bulk("integer")])]);
        assert_eq!(
            JsonKind::from_type_reply(Some(&resp3)),
            Some(JsonKind::Number)
        );
        // 旧式路径：裸的类型词
        assert_eq!(
            JsonKind::from_type_reply(Some(&bulk("string"))),
            Some(JsonKind::String)
        );
    }

    #[test]
    fn json_type_replies_without_exactly_one_kind_are_none() {
        use redis::Value;
        let bulk = |text: &str| Value::BulkString(text.as_bytes().to_vec());
        // key 不存在：nil；RESP3 RedisJSON 是 [nil]
        assert_eq!(JsonKind::from_type_reply(Some(&Value::Nil)), None);
        assert_eq!(
            JsonKind::from_type_reply(Some(&Value::Array(vec![Value::Nil]))),
            None
        );
        // 路径不存在
        assert_eq!(JsonKind::from_type_reply(Some(&Value::Array(vec![]))), None);
        // 多处匹配
        let many = Value::Array(vec![bulk("object"), bulk("array")]);
        assert_eq!(JsonKind::from_type_reply(Some(&many)), None);
        // key 不是 JSON（错误格；`ServerError` 的内部表示是 crate 私有的，借解析器造一格）
        let error = redis::parse_redis_value(b"-WRONGTYPE Not a JSON document key\r\n").unwrap();
        assert!(matches!(error, Value::ServerError(_)));
        assert_eq!(JsonKind::from_type_reply(Some(&error)), None);
        assert_eq!(JsonKind::from_type_reply(None), None);
        // 不认识的词
        let odd = Value::Array(vec![bulk("decimal")]);
        assert_eq!(JsonKind::from_type_reply(Some(&odd)), None);
    }

    #[test]
    fn clone_phases_have_english_fallbacks() {
        assert_eq!(
            ClonePhase::Reading.fallback(false),
            "Reading the full snapshot"
        );
        assert_eq!(
            ClonePhase::Reading.fallback(true),
            "Snapshot read; preparing to write the target"
        );
    }
}

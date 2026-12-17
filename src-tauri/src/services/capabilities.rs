//! 服务端身份与能力探测。见 doc/backend/capabilities.md。
//!
//! 三个维度分开：**身份**（`INFO server`）、**能力**（`COMMAND INFO` + 静态注册表）、
//! **权限**（不预检，执行时的 `NOPERM` 映射成 `AppError::PermissionDenied`）。
//! 这里只管前两个。

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::error::{AppError, AppResult, ErrorArg, ErrorArgs};
use crate::state::{AppState, RedisSessionRuntime};

/* ── 身份 ─────────────────────────────────────────────── */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerFlavor {
    Redis,
    Valkey,
    Dragonfly,
    Keydb,
    Unknown,
}

impl ServerFlavor {
    /// 实现的名字，原样显示，不翻译。`Unknown` 没有版本号，走不到需要显示它的句子里。
    fn display(self) -> &'static str {
        match self {
            ServerFlavor::Redis => "Redis",
            ServerFlavor::Valkey => "Valkey",
            ServerFlavor::Dragonfly => "Dragonfly",
            ServerFlavor::Keydb => "KeyDB",
            ServerFlavor::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerIdentity {
    pub flavor: ServerFlavor,
    /// 实现自己的版本号。能力判定只看它。
    pub version: Option<String>,
    /// `redis_version` 原值，只用于展示与排障 —— 兼容实现在这里报的是兼容声明，不是能力集。
    pub compat_version: Option<String>,
}

impl ServerIdentity {
    pub fn unknown() -> Self {
        Self {
            flavor: ServerFlavor::Unknown,
            version: None,
            compat_version: None,
        }
    }

    /// 按字段判定实现，不按版本号猜。判据均为实测（`tests/redis_capabilities.rs`）：
    ///
    /// - Valkey 8 起 `redis_version` 固定报 `7.2.4`，真实版本在 `valkey_version`，另有 `server_name:valkey`
    /// - Dragonfly 带 `dragonfly_version:df-v2.0.2`，`redis_version` 是兼容声明
    /// - KeyDB 6.3 的版本就写在 `redis_version`，`INFO server` 里唯一的特有字段是 `features`
    ///   （Redis 与其他实现都没有这一行）。没有这一行的老 KeyDB 会被认成 Redis 6.x ——
    ///   它本来就是 Redis 6 的分支，能力判定的结论一致
    pub fn parse(info: &str) -> Self {
        let fields: HashMap<&str, &str> = info
            .lines()
            .filter_map(|line| line.trim().split_once(':'))
            .map(|(name, value)| (name.trim(), value.trim()))
            .filter(|(_, value)| !value.is_empty())
            .collect();
        let field = |name: &str| fields.get(name).map(|value| value.to_string());
        let compat_version = field("redis_version");

        let (flavor, version) = if fields.get("server_name") == Some(&"valkey")
            || fields.contains_key("valkey_version")
        {
            (ServerFlavor::Valkey, field("valkey_version"))
        } else if let Some(raw) = fields.get("dragonfly_version") {
            let trimmed = raw.trim_start_matches("df-").trim_start_matches('v');
            (ServerFlavor::Dragonfly, Some(trimmed.to_string()))
        } else if fields.contains_key("features") && compat_version.is_some() {
            (ServerFlavor::Keydb, compat_version.clone())
        } else if compat_version.is_some() {
            (ServerFlavor::Redis, compat_version.clone())
        } else {
            return Self::unknown();
        };

        Self {
            flavor,
            version,
            compat_version,
        }
    }

    /// 「Valkey 8.1.1」：实现名加它自己的版本，不翻译。界面上一律用它，不要自己拼「Redis x」。
    pub fn label(&self) -> String {
        let mut label = self.flavor.display().to_string();
        if let Some(version) = &self.version {
            label.push(' ');
            label.push_str(version);
        }
        label
    }

    /// 兼容声明与真实版本不同时，要附在标签后面的 `redis_version`（前端措辞成「兼容声明 redis_version x」）。
    pub fn compat_note(&self) -> Option<String> {
        self.compat_version
            .as_ref()
            .filter(|compat| {
                self.flavor != ServerFlavor::Redis && self.version.as_ref() != Some(*compat)
            })
            .cloned()
    }

    fn version_number(&self) -> Option<(u32, u32)> {
        let mut parts = self.version.as_deref()?.split('.');
        let major = parts.next()?.trim().parse().ok()?;
        let minor = parts
            .next()
            .and_then(|part| part.trim().parse().ok())
            .unwrap_or(0);
        Some((major, minor))
    }
}

/* ── 能力 ─────────────────────────────────────────────── */

/// 注册表的键。TS 侧是 `ipc.ts` 的 `CAPABILITY_IDS`，两边手改；功能名在前端词典里按它取。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CapabilityId {
    ExpireConditions,
    SetKeepTtl,
    Scripting,
    XtrimMinId,
    HashFieldTtl,
    HashSetEx,
    Xautoclaim,
    Xnack,
    Xackdel,
    StreamRefPolicy,
    XtrimRefPolicy,
}

impl CapabilityId {
    /// 序列化出来的名字，错误的 `args.capability` 用它。
    pub fn as_str(self) -> &'static str {
        match self {
            CapabilityId::ExpireConditions => "expireConditions",
            CapabilityId::SetKeepTtl => "setKeepTtl",
            CapabilityId::Scripting => "scripting",
            CapabilityId::XtrimMinId => "xtrimMinId",
            CapabilityId::HashFieldTtl => "hashFieldTtl",
            CapabilityId::HashSetEx => "hashSetEx",
            CapabilityId::Xautoclaim => "xautoclaim",
            CapabilityId::Xnack => "xnack",
            CapabilityId::Xackdel => "xackdel",
            CapabilityId::StreamRefPolicy => "streamRefPolicy",
            CapabilityId::XtrimRefPolicy => "xtrimRefPolicy",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CapabilityState {
    Supported,
    Unsupported,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capability {
    pub state: CapabilityState,
    /// 按登记项的「未知时」策略折算后的结论。前端只认它，不再自己决定 unknown 算什么。
    pub usable: bool,
    /// 结论的依据。判断只在后端，前端按 `kind` 措辞（unknown 时再按 `usable` 接上策略）。
    pub reason: CapabilityReason,
}

/// 能力结论的依据。句子在前端词典（`capabilities`），功能名按 `CapabilityId` 取。
/// `server` 是「Valkey 8.1.10」这类标签，不翻译；`compat_version` 只在兼容声明与真实版本不同时有。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CapabilityReason {
    /// 命令级判据：`COMMAND INFO` 里有这条命令。
    CommandListed { command: &'static str },
    /// 参数级判据：该实现、该版本支持（`since` 是 `Always` 或版本够）。
    Available {
        server: String,
        compat_version: Option<String>,
    },
    /// 参数级判据：版本低于 `since` 里登记的。`min` 是「7.0」。
    NeedsVersion {
        server: String,
        compat_version: Option<String>,
        flavor: &'static str,
        min: String,
    },
    /// 命令不存在或已被 `rename-command` 改名。
    CommandMissing { command: &'static str },
    /// 读不到服务端版本（`INFO` 被 ACL 或 `rename-command` 拒绝）。
    VersionUnreadable,
    /// 该实现没在 `since` 里登记。
    FlavorUnregistered {
        server: String,
        compat_version: Option<String>,
    },
    /// `COMMAND` 被 ACL 拒绝。
    ProbeDenied,
    /// `COMMAND INFO` 因为别的原因拿不到。
    ProbeUnavailable,
    /// 受保护的命令被服务端以「不认识」拒绝，本会话内降为不支持。
    RejectedAtRuntime,
}

impl CapabilityReason {
    /// 平铺成 `redis.capability_unsupported` 的 args：字段同序列化出来的样子，空的不写。
    pub fn error_args(&self) -> ErrorArgs {
        let mut args = ErrorArgs::new();
        let mut put = |name: &str, value: &str| {
            args.insert(name.to_string(), ErrorArg::from(value));
        };
        let kind = match self {
            CapabilityReason::CommandListed { .. } => "commandListed",
            CapabilityReason::Available { .. } => "available",
            CapabilityReason::NeedsVersion { .. } => "needsVersion",
            CapabilityReason::CommandMissing { .. } => "commandMissing",
            CapabilityReason::VersionUnreadable => "versionUnreadable",
            CapabilityReason::FlavorUnregistered { .. } => "flavorUnregistered",
            CapabilityReason::ProbeDenied => "probeDenied",
            CapabilityReason::ProbeUnavailable => "probeUnavailable",
            CapabilityReason::RejectedAtRuntime => "rejectedAtRuntime",
        };
        put("kind", kind);
        match self {
            CapabilityReason::CommandListed { command }
            | CapabilityReason::CommandMissing { command } => put("command", command),
            CapabilityReason::Available {
                server,
                compat_version,
            }
            | CapabilityReason::FlavorUnregistered {
                server,
                compat_version,
            } => {
                put("server", server);
                if let Some(compat) = compat_version {
                    put("compatVersion", compat);
                }
            }
            CapabilityReason::NeedsVersion {
                server,
                compat_version,
                flavor,
                min,
            } => {
                put("server", server);
                if let Some(compat) = compat_version {
                    put("compatVersion", compat);
                }
                put("flavor", flavor);
                put("min", min);
            }
            CapabilityReason::VersionUnreadable
            | CapabilityReason::ProbeDenied
            | CapabilityReason::ProbeUnavailable
            | CapabilityReason::RejectedAtRuntime => {}
        }
        args
    }
}

pub type Capabilities = BTreeMap<CapabilityId, Capability>;

enum Criterion {
    /// `COMMAND INFO` 里存在即支持。
    Command(&'static str),
    /// 命令存在，且该实现的版本不低于 `since` 里登记的值。没登记的实现得 unknown ——
    /// 没把握就不填，不要硬编一个版本号。
    Argument {
        command: &'static str,
        since: &'static [(ServerFlavor, Since)],
    },
}

#[derive(Clone, Copy)]
enum Since {
    /// 该实现的所有版本都有（例如 Valkey 从 Redis 7.2.4 分叉，7.0 的参数全都在）。
    Always,
    Version(u32, u32),
}

/// 判据只有一条：**不支持时会不会静默做错事**。会，就 `Disable`；只会大声报错，就可以 `Allow`。
#[derive(Clone, Copy, PartialEq, Eq)]
enum WhenUnknown {
    Disable,
    Allow,
}

/// 功能名不在这里：它是界面文案，在前端词典里按 `CapabilityId` 取（`capabilities.label`）。
struct Entry {
    id: CapabilityId,
    criterion: Criterion,
    when_unknown: WhenUnknown,
}

/// 每一项随它的第一个用户一起登记；没人用的条目没人验证，迟早写错。
const REGISTRY: &[Entry] = &[
    // 用户：批量 TTL 的条件 flag。低版本收到直接报错，但界面要提前说而不是等报错 ——
    // 未知时禁用：挡住的代价只是少一个选项。
    Entry {
        id: CapabilityId::ExpireConditions,
        criterion: Criterion::Argument {
            command: "EXPIRE",
            since: &[
                (ServerFlavor::Redis, Since::Version(7, 0)),
                (ServerFlavor::Valkey, Since::Always),
            ],
        },
        when_unknown: WhenUnknown::Disable,
    },
    // 用户：STRING 保存。未知时允许：一律禁用会把认不出的兼容实现上的保存整个挡死，
    // 而服务端真不支持时 SET 会报语法错误，不会静默清掉 TTL。
    Entry {
        id: CapabilityId::SetKeepTtl,
        criterion: Criterion::Argument {
            command: "SET",
            since: &[
                (ServerFlavor::Redis, Since::Version(6, 0)),
                (ServerFlavor::Valkey, Since::Always),
            ],
        },
        when_unknown: WhenUnknown::Allow,
    },
    // 用户：新建 / 克隆 / List 按下标删除，以及 KEEPTTL 不可用时的保存。
    // 未知时允许：这些是基础路径，被拒时 EVAL 会大声报错。
    Entry {
        id: CapabilityId::Scripting,
        criterion: Criterion::Command("EVAL"),
        when_unknown: WhenUnknown::Allow,
    },
    // 用户：Stream 的「裁剪…」对话框里「删除早于某 ID 的」。未知时允许：不支持 MINID 的服务端
    // 对整条 XTRIM 报语法错误，不会把阈值当成别的东西静默删错（并且会触发运行时降级）。
    Entry {
        id: CapabilityId::XtrimMinId,
        criterion: Criterion::Argument {
            command: "XTRIM",
            since: &[
                (ServerFlavor::Redis, Since::Version(6, 2)),
                (ServerFlavor::Valkey, Since::Always),
            ],
        },
        when_unknown: WhenUnknown::Allow,
    },
    // 用户：Hash 字段 TTL 的读写（values/hash.rs 的 `get_hash_entries` 取 HTTL、`set_hash_field_ttl`、
    // 带 ttl 的 `set_hash_field`），以及保存与改名判断字段上可不可能有 TTL（`hash_save_path`、
    // `hash_rename_path`）。判据是 HPERSIST 而不是 HEXPIRE：Dragonfly 有 HEXPIRE、HTTL，却没有
    // HPERSIST / HPEXPIRE / HPTTL / HPEXPIREAT，按 HEXPIRE 判会把整套字段 TTL 操作误判为可用。
    // 用 Argument 而不是 Command：COMMAND 被 ACL 拒绝时还能按版本号得出结论。
    // 未知时禁用：usable 只决定字段 TTL 的操作给不给用，挡住的代价只是少一组操作。
    // 保存路径不看 usable 而看 state —— unknown 的服务端上字段可能真有 TTL，不能当成没有。
    Entry {
        id: CapabilityId::HashFieldTtl,
        criterion: Criterion::Argument {
            command: "HPERSIST",
            since: &[
                (ServerFlavor::Redis, Since::Version(7, 4)),
                (ServerFlavor::Valkey, Since::Version(9, 0)),
            ],
        },
        when_unknown: WhenUnknown::Disable,
    },
    // 用户：Hash 字段的保存（`HSETEX … KEEPTTL`）。未知时允许：不认 HSETEX 的服务端报
    // unknown command 或语法错误，大声失败并触发运行时降级，不会静默清掉字段 TTL。
    // Dragonfly 实测支持 KEEPTTL，但最低版本不知道，不填 since（得 unknown → 照常尝试）。
    Entry {
        id: CapabilityId::HashSetEx,
        criterion: Criterion::Argument {
            command: "HSETEX",
            since: &[
                (ServerFlavor::Redis, Since::Version(8, 0)),
                (ServerFlavor::Valkey, Since::Version(9, 0)),
            ],
        },
        when_unknown: WhenUnknown::Allow,
    },
    // 用户：Stream 消费组页的「认领闲置消息…」（values/stream_pel.rs 的 `stream_autoclaim`）。命令是 6.2 加的。
    // 未知时允许：不认的服务端对整条命令报 unknown command，不会认领错东西（并且会触发运行时降级）。
    Entry {
        id: CapabilityId::Xautoclaim,
        criterion: Criterion::Command("XAUTOCLAIM"),
        when_unknown: WhenUnknown::Allow,
    },
    // 用户：Stream 待确认消息的「释放…」（values/stream_pel.rs 的 `stream_nack`）。命令是 Redis 8.8 加的。
    // 未知时允许：理由同上，不认的服务端报 unknown command。
    Entry {
        id: CapabilityId::Xnack,
        criterion: Criterion::Command("XNACK"),
        when_unknown: WhenUnknown::Allow,
    },
    // 用户：Stream 待确认消息的「确认并删除…」（values/stream_write.rs 的 `stream_ack_delete`）。
    // 命令是 Redis 8.2 加的，Valkey 9.2 起也有；按 COMMAND INFO 判，不用按实现登记版本。
    // 未知时禁用：不认的服务端只会报 unknown command，但选了 ACKED 以为「只删大家都确认过的」是安全的，
    // 这个预期要靠能力守住；挡住的代价只是少一个入口。
    Entry {
        id: CapabilityId::Xackdel,
        criterion: Criterion::Command("XACKDEL"),
        when_unknown: WhenUnknown::Disable,
    },
    // 用户：条目页「删除勾选」的引用策略（values/stream_write.rs 的 `stream_delete_ex`）。
    // 判据是 XDELEX 这条命令：Redis 8.2 起有，Valkey 9.2 起也有。
    // 未知时禁用，理由同 xackdel。
    Entry {
        id: CapabilityId::StreamRefPolicy,
        criterion: Criterion::Command("XDELEX"),
        when_unknown: WhenUnknown::Disable,
    },
    // 用户：「裁剪…」的策略参数（values/stream_write.rs 的 `stream_trim` 带 policy）。
    // 判据是 XTRIM 的参数级能力：Redis 8.2 起认 KEEPREF / DELREF / ACKED。
    // 不和 streamRefPolicy 合并：Valkey 9.2 有 XDELEX 与 XACKDEL，却还不认 XTRIM 的策略参数
    // （9.2.2 实测 syntax error），两者不在同一个版本范围里。
    // Valkey 没登记 since —— 不知道哪个版本会加，得 unknown；未知时禁用，理由同上。
    Entry {
        id: CapabilityId::XtrimRefPolicy,
        criterion: Criterion::Argument {
            command: "XTRIM",
            since: &[(ServerFlavor::Redis, Since::Version(8, 2))],
        },
        when_unknown: WhenUnknown::Disable,
    },
];

fn entry(id: CapabilityId) -> &'static Entry {
    REGISTRY
        .iter()
        .find(|entry| entry.id == id)
        .expect("every CapabilityId is registered")
}

/// 建连时 `COMMAND INFO` 要问的命令：注册表引用到的，去重。静态、有限，回复体积有上界。
pub fn probed_commands() -> Vec<&'static str> {
    let mut names = Vec::new();
    for entry in REGISTRY {
        let name = match entry.criterion {
            Criterion::Command(name) => name,
            Criterion::Argument { command, .. } => command,
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// `COMMAND INFO c1 … cN` 的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandProbe {
    /// 名单里存在的命令（大写）。回复里是 nil 的不在这里：不存在，或已被 `rename-command` 改名 ——
    /// 按原名发不出去，这个结论对功能路径是对的。
    Listed(Vec<&'static str>),
    /// `COMMAND` 被 ACL 拒绝。这不代表服务端不支持什么。
    Denied,
    /// 其他原因拿不到（被改名、兼容实现不支持、回复形状不对）。
    Unavailable,
}

impl CommandProbe {
    pub fn parse(names: &[&'static str], reply: Option<&redis::Value>) -> Self {
        match reply {
            Some(redis::Value::Array(items)) if items.len() == names.len() => CommandProbe::Listed(
                names
                    .iter()
                    .zip(items)
                    .filter(|(_, item)| !matches!(item, redis::Value::Nil))
                    .map(|(name, _)| *name)
                    .collect(),
            ),
            Some(redis::Value::ServerError(error))
                if error.kind() == Some(redis::ServerErrorKind::NoPerm) =>
            {
                CommandProbe::Denied
            }
            _ => CommandProbe::Unavailable,
        }
    }

    fn has(&self, command: &str) -> Option<bool> {
        match self {
            CommandProbe::Listed(present) => Some(present.contains(&command)),
            CommandProbe::Denied | CommandProbe::Unavailable => None,
        }
    }
}

pub fn evaluate(identity: &ServerIdentity, probe: &CommandProbe) -> Capabilities {
    REGISTRY
        .iter()
        .map(|entry| (entry.id, evaluate_entry(entry, identity, probe)))
        .collect()
}

fn evaluate_entry(entry: &Entry, identity: &ServerIdentity, probe: &CommandProbe) -> Capability {
    match entry.criterion {
        Criterion::Command(command) => match probe.has(command) {
            Some(true) => supported(CapabilityReason::CommandListed { command }),
            Some(false) => missing(command),
            None => unknown(entry, probe_unavailable(probe)),
        },
        Criterion::Argument { command, since } => {
            // COMMAND INFO 只能把结论往「不支持」推：命令被改名了，参数再新也发不出去。
            // 它拿不到时不改变结论 —— 参数级能力本质上是「某版本起」，判据是版本号。
            if probe.has(command) == Some(false) {
                return missing(command);
            }
            let Some(version) = identity.version_number() else {
                return unknown(entry, CapabilityReason::VersionUnreadable);
            };
            let server = identity.label();
            let compat_version = identity.compat_note();
            match since
                .iter()
                .find(|(flavor, _)| *flavor == identity.flavor)
                .map(|(_, since)| *since)
            {
                None => unknown(
                    entry,
                    CapabilityReason::FlavorUnregistered {
                        server,
                        compat_version,
                    },
                ),
                Some(Since::Always) => supported(CapabilityReason::Available {
                    server,
                    compat_version,
                }),
                Some(Since::Version(major, minor)) if version >= (major, minor) => {
                    supported(CapabilityReason::Available {
                        server,
                        compat_version,
                    })
                }
                Some(Since::Version(major, minor)) => Capability {
                    state: CapabilityState::Unsupported,
                    usable: false,
                    reason: CapabilityReason::NeedsVersion {
                        server,
                        compat_version,
                        flavor: identity.flavor.display(),
                        min: format!("{major}.{minor}"),
                    },
                },
            }
        }
    }
}

fn supported(reason: CapabilityReason) -> Capability {
    Capability {
        state: CapabilityState::Supported,
        usable: true,
        reason,
    }
}

fn missing(command: &'static str) -> Capability {
    Capability {
        state: CapabilityState::Unsupported,
        usable: false,
        reason: CapabilityReason::CommandMissing { command },
    }
}

/// 未知时的策略落在 `usable` 上；前端按它在句子后面接上「照常尝试」或「按不支持处理」。
fn unknown(entry: &Entry, reason: CapabilityReason) -> Capability {
    Capability {
        state: CapabilityState::Unknown,
        usable: entry.when_unknown == WhenUnknown::Allow,
        reason,
    }
}

fn probe_unavailable(probe: &CommandProbe) -> CapabilityReason {
    match probe {
        CommandProbe::Denied => CapabilityReason::ProbeDenied,
        _ => CapabilityReason::ProbeUnavailable,
    }
}

/* ── 运行时降级 ───────────────────────────────────────── */

/// 会话能力变化的推送，经 `redis://capability-change` 到前端。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityChangeEvent {
    pub connection_id: String,
    pub id: CapabilityId,
    pub capability: Capability,
}

/// 受保护的命令回了这些错误，说明建连时的判断错了（判据写错、集群节点不一致、兼容实现谎报）。
///
/// 只认「命令或参数不被认识」这一类。脚本里的业务错误、`NOPERM`、`WRONGTYPE` 都不算 ——
/// 它们与能力无关，降级会把一个可用的功能在整个会话里置灰。
pub fn looks_unsupported(id: CapabilityId, detail: &str) -> bool {
    match entry(id).criterion {
        Criterion::Command(_) => detail.to_ascii_lowercase().contains("unknown command"),
        Criterion::Argument { .. } => looks_unsupported_as_argument(detail),
    }
}

/// 参数级的口径：命令不认识，或者参数不认识（`syntax error` / `wrong number of arguments`）。
pub fn looks_unsupported_as_argument(detail: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    detail.contains("unknown command")
        || detail.contains("syntax error")
        || detail.contains("wrong number of arguments")
}

/// 会话内把这一项降为 unsupported，推给前端，并给出本次操作的错误。
///
/// **不自动重试、不换路径重做**：用户点的是保存，换一种方式悄悄执行不是他确认过的东西。
fn degrade(
    state: &AppState,
    connection_id: &str,
    runtime: &RedisSessionRuntime,
    id: CapabilityId,
    detail: String,
) -> AppError {
    let capability = Capability {
        state: CapabilityState::Unsupported,
        usable: false,
        reason: CapabilityReason::RejectedAtRuntime,
    };
    runtime.set_capability(id, capability.clone());
    if let Some(sink) = state.capability_sink.get() {
        sink(CapabilityChangeEvent {
            connection_id: connection_id.to_string(),
            id,
            capability,
        });
    }
    // 没有 reason：前端说「本次操作没有执行」，detail 是服务端原话
    AppError::CapabilityUnsupported {
        capability: id,
        reason: None,
        detail: Some(detail),
    }
}

/// 功能入口的守卫：前端本应已经置灰，这是后端一侧的同一条规则。
pub fn require(runtime: &RedisSessionRuntime, id: CapabilityId) -> AppResult<()> {
    let capability = runtime.capability(id);
    if capability.usable {
        return Ok(());
    }
    Err(AppError::CapabilityUnsupported {
        capability: id,
        reason: Some(capability.reason),
        detail: None,
    })
}

/// 受能力保护的命令的结果：服务端回了「不认识」类错误就降级该项（§ 运行时降级），
/// 其余原样返回。
pub fn guard<T>(
    state: &AppState,
    connection_id: &str,
    runtime: &RedisSessionRuntime,
    id: CapabilityId,
    result: AppResult<T>,
) -> AppResult<T> {
    match result {
        Err(AppError::RedisCommandFailed(detail)) if looks_unsupported(id, &detail) => {
            Err(degrade(state, connection_id, runtime, id, detail))
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REDIS_6: &str =
        "# Server\r\nredis_version:6.2.14\r\nredis_git_sha1:00000000\r\nredis_mode:standalone\r\n";
    const REDIS_7: &str = "# Server\r\nredis_version:7.2.4\r\nredis_mode:standalone\r\n";
    // 以下样本取自真实服务端（valkey/valkey:8-alpine、dragonflydb、eqalpha/keydb）
    const VALKEY_8: &str = "# Server\r\nredis_version:7.2.4\r\nserver_name:valkey\r\nvalkey_version:8.1.10\r\nvalkey_release_stage:ga\r\n";
    const DRAGONFLY: &str =
        "# Server\r\nredis_version:7.4.0\r\ndragonfly_version:df-v2.0.2\r\nredis_mode:standalone\r\n";
    const KEYDB: &str = "# Server\r\nredis_version:6.3.4\r\nredis_mode:standalone\r\nexecutable:/data/keydb-server\r\nfeatures:cluster_mget\r\n";
    // redis:7-alpine（7.4.12）、redis:8-alpine（8.12.0）、valkey/valkey:9.2-alpine（9.2.2）
    const REDIS_74: &str = "# Server\r\nredis_version:7.4.12\r\nredis_mode:standalone\r\n";
    const REDIS_8: &str = "# Server\r\nredis_version:8.12.0\r\nredis_mode:standalone\r\n";
    const VALKEY_9: &str = "# Server\r\nredis_version:7.2.4\r\nserver_name:valkey\r\nvalkey_version:9.2.2\r\nvalkey_release_stage:ga\r\n";

    fn all_listed() -> CommandProbe {
        CommandProbe::Listed(probed_commands())
    }

    fn capability(identity: &ServerIdentity, probe: &CommandProbe, id: CapabilityId) -> Capability {
        evaluate(identity, probe).remove(&id).unwrap()
    }

    #[test]
    fn identifies_each_implementation_by_its_own_fields() {
        let redis = ServerIdentity::parse(REDIS_7);
        assert_eq!(redis.flavor, ServerFlavor::Redis);
        assert_eq!(redis.version.as_deref(), Some("7.2.4"));
        assert_eq!(redis.label(), "Redis 7.2.4");
        assert_eq!(redis.compat_note(), None);

        let valkey = ServerIdentity::parse(VALKEY_8);
        assert_eq!(valkey.flavor, ServerFlavor::Valkey);
        assert_eq!(valkey.version.as_deref(), Some("8.1.10"));
        assert_eq!(valkey.compat_version.as_deref(), Some("7.2.4"));
        // 标签只写实现自己的版本；兼容声明另给，由前端措辞
        assert_eq!(valkey.label(), "Valkey 8.1.10");
        assert_eq!(valkey.compat_note().as_deref(), Some("7.2.4"));

        let dragonfly = ServerIdentity::parse(DRAGONFLY);
        assert_eq!(dragonfly.flavor, ServerFlavor::Dragonfly);
        assert_eq!(dragonfly.version.as_deref(), Some("2.0.2"));

        let keydb = ServerIdentity::parse(KEYDB);
        assert_eq!(keydb.flavor, ServerFlavor::Keydb);
        assert_eq!(keydb.version.as_deref(), Some("6.3.4"));
        assert_eq!(keydb.label(), "KeyDB 6.3.4");
        // KeyDB 的版本就是 redis_version，没有另外的兼容声明可说
        assert_eq!(keydb.compat_note(), None);
    }

    #[test]
    fn missing_blank_or_empty_info_reads_as_unknown_identity() {
        assert_eq!(ServerIdentity::parse(""), ServerIdentity::unknown());
        assert_eq!(
            ServerIdentity::parse("# Server\r\nos:Linux\r\n"),
            ServerIdentity::unknown()
        );
        assert_eq!(
            ServerIdentity::parse("redis_version:\r\n"),
            ServerIdentity::unknown()
        );
        // 行首缩进与 \r 不能留在值里，否则会污染版本号比较
        let padded = ServerIdentity::parse("  redis_version: 6.2.14 \r\n");
        assert_eq!(padded.version.as_deref(), Some("6.2.14"));
        // 别被前缀相同的字段骗了
        assert_eq!(
            ServerIdentity::parse("redis_version_extra:1.2.3\r\n"),
            ServerIdentity::unknown()
        );
    }

    #[test]
    fn valkey_is_judged_by_its_own_version_not_the_compat_declaration() {
        // Valkey 9 有 Redis 7.4 才有的东西；按 redis_version 7.2.4 判会判反。
        // 这里换个方向验证：Valkey 的 since 是 Always，与 compat 版本无关。
        let valkey = ServerIdentity::parse(VALKEY_8);
        let cap = capability(&valkey, &all_listed(), CapabilityId::ExpireConditions);
        assert_eq!(cap.state, CapabilityState::Supported);
        assert_eq!(
            cap.reason,
            CapabilityReason::Available {
                server: "Valkey 8.1.10".into(),
                compat_version: Some("7.2.4".into()),
            }
        );
    }

    #[test]
    fn argument_capabilities_follow_the_since_table() {
        let redis6 = ServerIdentity::parse(REDIS_6);
        let expire = capability(&redis6, &all_listed(), CapabilityId::ExpireConditions);
        assert_eq!(expire.state, CapabilityState::Unsupported);
        assert!(!expire.usable);
        assert_eq!(
            expire.reason,
            CapabilityReason::NeedsVersion {
                server: "Redis 6.2.14".into(),
                compat_version: None,
                flavor: "Redis",
                min: "7.0".into(),
            }
        );
        let keep = capability(&redis6, &all_listed(), CapabilityId::SetKeepTtl);
        assert_eq!(keep.state, CapabilityState::Supported);

        let redis5 = ServerIdentity::parse("redis_version:5.0.14\r\n");
        let keep = capability(&redis5, &all_listed(), CapabilityId::SetKeepTtl);
        assert_eq!(keep.state, CapabilityState::Unsupported);
    }

    /// MINID 是 6.2 加的：6.0 有 XTRIM 却不认这个参数，分界不在大版本上。
    #[test]
    fn xtrim_min_id_starts_at_redis_6_2() {
        let redis60 = ServerIdentity::parse("redis_version:6.0.20\r\n");
        let trim = capability(&redis60, &all_listed(), CapabilityId::XtrimMinId);
        assert_eq!(trim.state, CapabilityState::Unsupported);
        assert!(!trim.usable);
        assert_eq!(
            trim.reason,
            CapabilityReason::NeedsVersion {
                server: "Redis 6.0.20".into(),
                compat_version: None,
                flavor: "Redis",
                min: "6.2".into(),
            }
        );

        let redis6 = ServerIdentity::parse(REDIS_6);
        let trim = capability(&redis6, &all_listed(), CapabilityId::XtrimMinId);
        assert_eq!(trim.state, CapabilityState::Supported);

        let valkey = ServerIdentity::parse(VALKEY_8);
        let trim = capability(&valkey, &all_listed(), CapabilityId::XtrimMinId);
        assert_eq!(trim.state, CapabilityState::Supported);

        // KeyDB / Dragonfly 没登记：unknown，但照常尝试 —— 不支持时服务端报语法错误
        for info in [KEYDB, DRAGONFLY] {
            let trim = capability(
                &ServerIdentity::parse(info),
                &all_listed(),
                CapabilityId::XtrimMinId,
            );
            assert_eq!(trim.state, CapabilityState::Unknown);
            assert!(trim.usable, "xtrimMinId 未知时允许");
        }
        assert!(looks_unsupported(
            CapabilityId::XtrimMinId,
            "ERR syntax error"
        ));
    }

    /// 命令级判据：只看 COMMAND INFO，与版本号无关。XAUTOCLAIM 是 6.2 加的，XNACK 是 Redis 8.8 加的。
    #[test]
    fn xautoclaim_and_xnack_follow_command_info() {
        use CapabilityState::{Supported, Unknown, Unsupported};
        // redis:5-alpine 两条都没有；6.2 / 7.x / Valkey 有 XAUTOCLAIM 没有 XNACK；8.12 两条都有
        let without = |missing: &[&str]| {
            CommandProbe::Listed(
                probed_commands()
                    .into_iter()
                    .filter(|name| !missing.contains(name))
                    .collect(),
            )
        };
        let redis7 = ServerIdentity::parse(REDIS_7);
        for (probe, autoclaim, nack) in [
            (without(&["XAUTOCLAIM", "XNACK"]), Unsupported, Unsupported),
            (without(&["XNACK"]), Supported, Unsupported),
            (all_listed(), Supported, Supported),
            (CommandProbe::Denied, Unknown, Unknown),
            (CommandProbe::Unavailable, Unknown, Unknown),
        ] {
            let claim = capability(&redis7, &probe, CapabilityId::Xautoclaim);
            assert_eq!(claim.state, autoclaim, "{probe:?}: {:?}", claim.reason);
            let release = capability(&redis7, &probe, CapabilityId::Xnack);
            assert_eq!(release.state, nack, "{probe:?}: {:?}", release.reason);
            // 未知时都允许：不认的服务端只会对整条命令报 unknown command
            assert_eq!(claim.usable, autoclaim != Unsupported);
            assert_eq!(release.usable, nack != Unsupported);
        }
        assert_eq!(
            capability(&redis7, &without(&["XNACK"]), CapabilityId::Xnack).reason,
            CapabilityReason::CommandMissing { command: "XNACK" }
        );
        assert_eq!(
            capability(&redis7, &all_listed(), CapabilityId::Xnack).reason,
            CapabilityReason::CommandListed { command: "XNACK" }
        );
        assert!(looks_unsupported(
            CapabilityId::Xnack,
            "ERR unknown command 'XNACK', with args beginning with: "
        ));
        // 命令级能力不把语法错误当成不支持：那是参数拼错了，不是服务端没有这条命令
        assert!(!looks_unsupported(
            CapabilityId::Xautoclaim,
            "ERR syntax error"
        ));
    }

    /// 8.2 的两项都是命令级判据，未知时禁用：「选了 ACKED 以为安全」的预期要靠能力守住。
    #[test]
    fn xackdel_and_ref_policy_follow_command_info_and_are_disabled_when_unknown() {
        use CapabilityState::{Supported, Unknown, Unsupported};
        let without = |missing: &[&str]| {
            CommandProbe::Listed(
                probed_commands()
                    .into_iter()
                    .filter(|name| !missing.contains(name))
                    .collect(),
            )
        };
        let redis7 = ServerIdentity::parse(REDIS_7);
        for (probe, expected) in [
            (without(&["XACKDEL", "XDELEX"]), Unsupported),
            (all_listed(), Supported),
            (CommandProbe::Denied, Unknown),
            (CommandProbe::Unavailable, Unknown),
        ] {
            for id in [CapabilityId::Xackdel, CapabilityId::StreamRefPolicy] {
                let cap = capability(&redis7, &probe, id);
                assert_eq!(cap.state, expected, "{id:?} {probe:?}: {:?}", cap.reason);
                assert_eq!(cap.usable, expected == Supported, "{id:?} {probe:?}");
            }
        }
        let denied = capability(&redis7, &CommandProbe::Denied, CapabilityId::Xackdel);
        assert_eq!(denied.reason, CapabilityReason::ProbeDenied);
        assert!(!denied.usable, "xackdel 未知时禁用");
        assert_eq!(
            capability(
                &redis7,
                &without(&["XDELEX"]),
                CapabilityId::StreamRefPolicy
            )
            .reason,
            CapabilityReason::CommandMissing { command: "XDELEX" }
        );
        // XDELEX 本身被拒只认 unknown command；XTRIM 里的策略参数被拒是 syntax error，走参数级的口径
        assert!(!looks_unsupported(
            CapabilityId::StreamRefPolicy,
            "ERR syntax error"
        ));
        assert!(looks_unsupported_as_argument("ERR syntax error"));
        assert!(looks_unsupported_as_argument(
            "ERR unknown command 'XDELEX', with args beginning with: "
        ));
        assert!(!looks_unsupported_as_argument(
            "WRONGTYPE Operation against a key holding the wrong kind of value"
        ));
    }

    /// XTRIM 的策略参数是参数级判据，与 XDELEX 的命令级判据分开：Valkey 9.2 有 XDELEX 却还不认
    /// XTRIM 的 KEEPREF / DELREF / ACKED（9.2.2 实测 syntax error），Valkey 不登记 since。
    #[test]
    fn xtrim_ref_policy_is_argument_level_and_separate_from_xdelex() {
        use CapabilityState::{Supported, Unknown, Unsupported};
        let redis8 = ServerIdentity::parse(REDIS_8);
        let cap = capability(&redis8, &all_listed(), CapabilityId::XtrimRefPolicy);
        assert_eq!(cap.state, Supported);
        assert_eq!(
            cap.reason,
            CapabilityReason::Available {
                server: "Redis 8.12.0".into(),
                compat_version: None,
            }
        );

        let redis74 = ServerIdentity::parse(REDIS_74);
        let cap = capability(&redis74, &all_listed(), CapabilityId::XtrimRefPolicy);
        assert_eq!(cap.state, Unsupported);
        assert!(!cap.usable);
        assert_eq!(
            cap.reason,
            CapabilityReason::NeedsVersion {
                server: "Redis 7.4.12".into(),
                compat_version: None,
                flavor: "Redis",
                min: "8.2".into(),
            }
        );

        let valkey9 = ServerIdentity::parse(VALKEY_9);
        let trim = capability(&valkey9, &all_listed(), CapabilityId::XtrimRefPolicy);
        assert_eq!(trim.state, Unknown);
        assert!(!trim.usable, "未知时禁用");
        assert_eq!(
            trim.reason,
            CapabilityReason::FlavorUnregistered {
                server: "Valkey 9.2.2".into(),
                compat_version: Some("7.2.4".into()),
            }
        );
        // 同一台 Valkey 9 的 XDELEX 是命令级判据，照常可用
        let delex = capability(&valkey9, &all_listed(), CapabilityId::StreamRefPolicy);
        assert_eq!(delex.state, Supported);

        let without_xtrim = CommandProbe::Listed(
            probed_commands()
                .into_iter()
                .filter(|name| *name != "XTRIM")
                .collect(),
        );
        let cap = capability(&redis8, &without_xtrim, CapabilityId::XtrimRefPolicy);
        assert_eq!(cap.state, Unsupported);
        assert_eq!(
            cap.reason,
            CapabilityReason::CommandMissing { command: "XTRIM" }
        );

        // 参数级判据认 syntax error；XDELEX 是命令级，语法错误不该降级它
        assert!(looks_unsupported(
            CapabilityId::XtrimRefPolicy,
            "ERR syntax error"
        ));
        assert!(!looks_unsupported(
            CapabilityId::StreamRefPolicy,
            "ERR syntax error"
        ));
    }

    /// 字段 TTL 是 Redis 7.4 / Valkey 9 加的，HSETEX 晚一步（Redis 8 / Valkey 9）：
    /// 7.4 上两项分开，正是保存要走脚本的那个区间。
    #[test]
    fn hash_field_ttl_and_hsetex_follow_their_own_since_tables() {
        use CapabilityState::{Supported, Unknown, Unsupported};
        let cases = [
            (REDIS_6, Unsupported, Unsupported),
            (REDIS_7, Unsupported, Unsupported),
            (REDIS_74, Supported, Unsupported),
            (REDIS_8, Supported, Supported),
            (VALKEY_8, Unsupported, Unsupported),
            (VALKEY_9, Supported, Supported),
            (KEYDB, Unknown, Unknown),
            (DRAGONFLY, Unknown, Unknown),
        ];
        for (info, field_ttl, set_ex) in cases {
            let identity = ServerIdentity::parse(info);
            let ttl = capability(&identity, &all_listed(), CapabilityId::HashFieldTtl);
            assert_eq!(ttl.state, field_ttl, "{info}: {:?}", ttl.reason);
            let ex = capability(&identity, &all_listed(), CapabilityId::HashSetEx);
            assert_eq!(ex.state, set_ex, "{info}: {:?}", ex.reason);
        }

        let redis74 = ServerIdentity::parse(REDIS_74);
        let ex = capability(&redis74, &all_listed(), CapabilityId::HashSetEx);
        assert_eq!(
            ex.reason,
            CapabilityReason::NeedsVersion {
                server: "Redis 7.4.12".into(),
                compat_version: None,
                flavor: "Redis",
                min: "8.0".into(),
            }
        );
        // 没登记的实现：字段 TTL 未知时禁用，HSETEX 未知时照常尝试
        let keydb = ServerIdentity::parse(KEYDB);
        assert!(!capability(&keydb, &all_listed(), CapabilityId::HashFieldTtl).usable);
        assert!(capability(&keydb, &all_listed(), CapabilityId::HashSetEx).usable);
    }

    /// Dragonfly 的真实探测结论（df-v2.0.2）：COMMAND INFO 里有 HSETEX、没有 HPERSIST。
    #[test]
    fn dragonfly_has_hsetex_but_not_the_full_field_ttl_family() {
        let probe = CommandProbe::Listed(vec!["EXPIRE", "SET", "EVAL", "XTRIM", "HSETEX"]);
        let dragonfly = ServerIdentity::parse(DRAGONFLY);
        let ttl = capability(&dragonfly, &probe, CapabilityId::HashFieldTtl);
        assert_eq!(ttl.state, CapabilityState::Unsupported);
        assert_eq!(
            ttl.reason,
            CapabilityReason::CommandMissing {
                command: "HPERSIST"
            }
        );
        let ex = capability(&dragonfly, &probe, CapabilityId::HashSetEx);
        assert_eq!(ex.state, CapabilityState::Unknown);
        assert!(ex.usable);
    }

    #[test]
    fn a_flavor_missing_from_since_is_unknown_never_supported() {
        // KeyDB 6.3 实测有 KEEPTTL、没有 EXPIRE NX，但它不在 since 表里 —— 没把握就是 unknown
        let keydb = ServerIdentity::parse(KEYDB);
        let expire = capability(&keydb, &all_listed(), CapabilityId::ExpireConditions);
        assert_eq!(expire.state, CapabilityState::Unknown);
        assert!(!expire.usable, "expireConditions 未知时禁用");
        assert_eq!(
            expire.reason,
            CapabilityReason::FlavorUnregistered {
                server: "KeyDB 6.3.4".into(),
                compat_version: None,
            }
        );

        let keep = capability(&keydb, &all_listed(), CapabilityId::SetKeepTtl);
        assert_eq!(keep.state, CapabilityState::Unknown);
        assert!(keep.usable, "setKeepTtl 未知时允许");
    }

    #[test]
    fn unknown_identity_leaves_argument_capabilities_unknown() {
        let cap = capability(
            &ServerIdentity::unknown(),
            &all_listed(),
            CapabilityId::ExpireConditions,
        );
        assert_eq!(cap.state, CapabilityState::Unknown);
        assert_eq!(cap.reason, CapabilityReason::VersionUnreadable);
    }

    #[test]
    fn command_info_reply_maps_to_three_states() {
        let names = probed_commands();
        assert_eq!(
            names,
            vec![
                "EXPIRE",
                "SET",
                "EVAL",
                "XTRIM",
                "HPERSIST",
                "HSETEX",
                "XAUTOCLAIM",
                "XNACK",
                "XACKDEL",
                "XDELEX"
            ]
        );

        let info = redis::Value::Array(vec![redis::Value::Int(1)]);
        let reply = redis::Value::Array(vec![
            info.clone(),
            info.clone(),
            redis::Value::Nil,
            info.clone(),
            info.clone(),
            info.clone(),
            info,
            redis::Value::Nil,
            redis::Value::Nil,
            redis::Value::Nil,
        ]);
        let probe = CommandProbe::parse(&names, Some(&reply));
        assert_eq!(
            probe,
            CommandProbe::Listed(vec![
                "EXPIRE",
                "SET",
                "XTRIM",
                "HPERSIST",
                "HSETEX",
                "XAUTOCLAIM"
            ])
        );

        let redis7 = ServerIdentity::parse(REDIS_7);
        let scripting = capability(&redis7, &probe, CapabilityId::Scripting);
        assert_eq!(scripting.state, CapabilityState::Unsupported);
        assert_eq!(
            scripting.reason,
            CapabilityReason::CommandMissing { command: "EVAL" }
        );
    }

    #[test]
    fn a_renamed_command_makes_its_argument_capability_unsupported() {
        let names = probed_commands();
        let info = redis::Value::Array(vec![redis::Value::Int(1)]);
        let reply = redis::Value::Array(vec![
            redis::Value::Nil,
            info.clone(),
            info.clone(),
            redis::Value::Nil,
            info.clone(),
            info.clone(),
            info.clone(),
            info.clone(),
            info.clone(),
            info,
        ]);
        let probe = CommandProbe::parse(&names, Some(&reply));
        let redis7 = ServerIdentity::parse(REDIS_7);
        let cap = capability(&redis7, &probe, CapabilityId::ExpireConditions);
        assert_eq!(cap.state, CapabilityState::Unsupported);
        let trim = capability(&redis7, &probe, CapabilityId::XtrimMinId);
        assert_eq!(trim.state, CapabilityState::Unsupported);
        assert_eq!(
            trim.reason,
            CapabilityReason::CommandMissing { command: "XTRIM" }
        );
    }

    /// `ServerError` 的内部表示是 crate 私有的，借解析器从 RESP 字节造一格。
    fn server_error(line: &str) -> redis::Value {
        redis::parse_redis_value(format!("-{line}\r\n").as_bytes()).unwrap()
    }

    #[test]
    fn a_rejected_command_probe_is_unknown_not_unsupported() {
        let names = probed_commands();
        let redis7 = ServerIdentity::parse(REDIS_7);

        let denied =
            server_error("NOPERM User viewer has no permissions to run the 'command|info' command");
        let probe = CommandProbe::parse(&names, Some(&denied));
        assert_eq!(probe, CommandProbe::Denied);
        let scripting = capability(&redis7, &probe, CapabilityId::Scripting);
        assert_eq!(scripting.state, CapabilityState::Unknown);
        assert!(scripting.usable, "scripting 未知时允许");
        assert_eq!(scripting.reason, CapabilityReason::ProbeDenied);
        // 参数级能力的判据是版本号，COMMAND 被拒不改变结论
        let expire = capability(&redis7, &probe, CapabilityId::ExpireConditions);
        assert_eq!(expire.state, CapabilityState::Supported);

        let renamed = server_error("ERR unknown command 'COMMAND'");
        assert_eq!(
            CommandProbe::parse(&names, Some(&renamed)),
            CommandProbe::Unavailable
        );
        assert_eq!(CommandProbe::parse(&names, None), CommandProbe::Unavailable);
        // 条数对不上就不信它，宁可 unknown
        let short = redis::Value::Array(vec![redis::Value::Nil]);
        assert_eq!(
            CommandProbe::parse(&names, Some(&short)),
            CommandProbe::Unavailable
        );
    }

    /// 前端按 `kind` 出句子：序列化的形状就是 `ipc.ts` 的 `CapabilityReason`。
    #[test]
    fn reasons_serialize_as_tagged_objects_and_flatten_into_error_args() {
        let reason = CapabilityReason::NeedsVersion {
            server: "Valkey 8.1.10".into(),
            compat_version: Some("7.2.4".into()),
            flavor: "Valkey",
            min: "9.0".into(),
        };
        assert_eq!(
            serde_json::to_value(&reason).unwrap(),
            serde_json::json!({
                "kind": "needsVersion",
                "server": "Valkey 8.1.10",
                "compatVersion": "7.2.4",
                "flavor": "Valkey",
                "min": "9.0"
            })
        );
        assert_eq!(
            serde_json::to_value(CapabilityReason::ProbeDenied).unwrap(),
            serde_json::json!({ "kind": "probeDenied" })
        );

        let payload = AppError::CapabilityUnsupported {
            capability: CapabilityId::HashFieldTtl,
            reason: Some(CapabilityReason::Available {
                server: "Redis 7.2.4".into(),
                compat_version: None,
            }),
            detail: None,
        }
        .payload();
        assert_eq!(payload.code, "redis.capability_unsupported");
        assert_eq!(
            serde_json::to_value(&payload.args).unwrap(),
            serde_json::json!({
                "capability": "hashFieldTtl",
                "kind": "available",
                "server": "Redis 7.2.4"
            })
        );

        // 运行时降级：只有 capability，detail 是服务端原话
        let degraded = AppError::CapabilityUnsupported {
            capability: CapabilityId::Xnack,
            reason: None,
            detail: Some("ERR unknown command 'XNACK'".into()),
        }
        .payload();
        assert_eq!(
            serde_json::to_value(&degraded.args).unwrap(),
            serde_json::json!({ "capability": "xnack" })
        );
    }

    #[test]
    fn only_unrecognised_command_or_argument_replies_trigger_degradation() {
        let keep = CapabilityId::SetKeepTtl;
        assert!(looks_unsupported(keep, "ERR syntax error"));
        assert!(looks_unsupported(
            CapabilityId::ExpireConditions,
            "ERR wrong number of arguments for 'expire' command"
        ));
        assert!(looks_unsupported(
            CapabilityId::Scripting,
            "ERR unknown command 'EVAL', with args beginning with: "
        ));
        // 命令级能力只认「命令不认识」：脚本里的语法错误是脚本的事，不是服务端缺能力
        assert!(!looks_unsupported(
            CapabilityId::Scripting,
            "ERR Error compiling script: syntax error"
        ));
        assert!(!looks_unsupported(keep, "NOPERM User u has no permissions"));
        assert!(!looks_unsupported(
            keep,
            "WRONGTYPE Operation against a key"
        ));
    }
}

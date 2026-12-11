use super::{
    decode_arg, decode_args, flatten_pairs, keep_ttl_refusal, pairs_to_entries, parse_scan_reply,
    HashPage,
};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{TtlCondition, TtlMode};
use crate::services::capabilities::{self, Capability, CapabilityId, CapabilityState};
use crate::services::connection::{session_runtime, writable_runtime};
use crate::services::redis_values::optional_bytes;
use crate::state::AppState;
use serde::{Deserialize, Serialize};

/* ── HASH ─────────────────────────────────────────────── */

pub async fn get_hash_entries(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    cursor: &str,
    pattern: Option<String>,
    count: Option<usize>,
) -> AppResult<HashPage> {
    let key = key.as_ref();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut command = redis::cmd("HSCAN");
    command.arg(key).arg(cursor);
    if let Some(pattern) = pattern.filter(|value| !value.is_empty()) {
        command.arg("MATCH").arg(pattern);
    }
    command.arg("COUNT").arg(count.unwrap_or(200));

    let (next_cursor, items) = parse_scan_reply(executor.query_raw(command).await?)?;
    let items = flatten_pairs(items);
    // 字段名的原始字节，不是展示用的 RedisText：非 UTF-8 的字段名按十六进制发出去就是另一个字段
    let fields: Option<Vec<Vec<u8>>> = items
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[field, _]| optional_bytes(Some(field)))
        .collect();
    let mut entries = pairs_to_entries(items);

    if runtime.capability(CapabilityId::HashFieldTtl).usable {
        if let Some(fields) = fields.filter(|fields| !fields.is_empty()) {
            let result = executor.query_raw(build_httl(key, &fields)).await;
            // 取不到 TTL 不让整页失败：服务端不认（降级推送照常发生）、ACL 禁了 HTTL、回复形状不对，
            // 这一页都只是没有 TTL 列的值，而不是打不开的 key
            let ttls = capabilities::guard(
                state,
                connection_id,
                &runtime,
                CapabilityId::HashFieldTtl,
                result,
            )
            .ok()
            .and_then(|reply| parse_field_ttls(reply, fields.len()));
            if let Some(ttls) = ttls {
                for (entry, ttl) in entries.iter_mut().zip(ttls) {
                    entry.ttl = Some(ttl);
                }
            }
        }
    }

    Ok(HashPage {
        entries,
        completed: next_cursor == "0",
        cursor: next_cursor,
    })
}

/// 一页字段的 `HTTL`。每页一条，不是每字段一条，见 doc/backend/ipc-contract.md「Hash 字段 TTL」。
fn build_httl(key: &[u8], fields: &[Vec<u8>]) -> redis::Cmd {
    let mut command = redis::cmd("HTTL");
    command.arg(key).arg("FIELDS").arg(fields.len()).arg(fields);
    command
}

/// `HTTL` 的回复：每个字段一格整数（-2 不存在、-1 无 TTL、否则秒数）。
/// 长度对不上、有一格不是整数，整页都按「没取到」处理 —— 对不上号的 TTL 比没有 TTL 更糟。
fn parse_field_ttls(reply: redis::Value, expected: usize) -> Option<Vec<i64>> {
    let redis::Value::Array(items) = reply else {
        return None;
    };
    if items.len() != expected {
        return None;
    }
    items
        .into_iter()
        .map(|item| match item {
            redis::Value::Int(seconds) => Some(seconds),
            _ => None,
        })
        .collect()
}

/* ── HASH 字段 TTL ────────────────────────────────────── */

/// 新增字段时随值一起写下的过期时间的两种表达。没有 persist：「不过期」就是不传 `ttl`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HashFieldTtlMode {
    /// 秒数
    Relative,
    /// unix 秒
    Absolute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HashFieldInitialTtl {
    pub mode: HashFieldTtlMode,
    pub value: i64,
}

/// 设置字段 TTL 的逐字段结局，由服务端的逐格回复码直译，顺序与请求的字段一致。
///
/// `HEXPIRE` / `HEXPIREAT`：-2 missing、0 conditionNotMet、1 applied、2 deleted（到期时刻为 0 或已过去，字段被删）；
/// `HPERSIST`：-2 missing、-1 noTtl（本来就不过期）、1 applied。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HashFieldTtlOutcome {
    Applied,
    Deleted,
    Missing,
    ConditionNotMet,
    NoTtl,
}

/// 字段 TTL 命令按这个数分块，每块一条完整的命令。单 key，集群下每一块都落在同一个节点。
const HASH_TTL_CHUNK: usize = 1_000;

/// 字段到期时刻的上限：9999 年底（unix 秒）。
///
/// Redis 字段 TTL 的上限是 2^48-1 毫秒（约公元 10889 年），超出时 `HEXPIRE` 报错。脚本路径
/// （`SET_HASH_FIELD_WITH_TTL_SCRIPT`）上那一步在 `HSET` 之后，脚本没有回滚，报错就留下一个永久字段；
/// 所以在发出去之前拦下，并给客户端与服务端的时钟差留足余量。
const MAX_FIELD_EXPIRY_UNIX: i64 = 253_402_300_799;

/// 两种模式下等于「立刻删除」的值一律拒绝，理由同 `task::validate_ttl_spec`：
/// `HEXPIRE … 0` 与过去的 `HEXPIREAT` 会把字段直接删掉（回复码 2），而用户要的是设过期时间。
fn check_field_expiry(mode: TtlMode, value: i64, now_unix: i64) -> AppResult<()> {
    let at = match mode {
        TtlMode::Persist => return Ok(()),
        TtlMode::Relative => {
            if value <= 0 {
                return Err(AppError::coded(ErrorCode::TtlRelativeTooShort).into());
            }
            now_unix.saturating_add(value)
        }
        TtlMode::Absolute => {
            if value <= now_unix {
                return Err(AppError::coded(ErrorCode::TtlAbsoluteInPast).into());
            }
            value
        }
    };
    if at > MAX_FIELD_EXPIRY_UNIX {
        return Err(AppError::coded(ErrorCode::TtlFieldTooFar).into());
    }
    Ok(())
}

pub fn hash_ttl_command_name(mode: TtlMode) -> &'static str {
    match mode {
        TtlMode::Persist => "HPERSIST",
        TtlMode::Relative => "HEXPIRE",
        TtlMode::Absolute => "HEXPIREAT",
    }
}

/// 校验并按 `HASH_TTL_CHUNK` 分块拼字段 TTL 命令。
///
/// 形状是 `HEXPIRE key seconds [NX|XX|GT|LT] FIELDS n f…`：条件 flag 在 `FIELDS` **之前**，
/// 和 key 级 `EXPIRE key seconds NX` 放在末尾不同 —— 放到字段后面会被当成又一个字段名。
/// `HPERSIST key FIELDS n f…` 没有值也没有条件。
fn build_hash_ttl_commands(
    mode: TtlMode,
    key: &[u8],
    value: Option<i64>,
    condition: Option<TtlCondition>,
    fields: &[Vec<u8>],
    now_unix: i64,
) -> AppResult<Vec<redis::Cmd>> {
    let value = match mode {
        TtlMode::Persist => {
            // 同 key 级 PERSIST：「不过期」时条件区整块禁用，这里是后端一侧的同一条规则
            if condition.is_some() {
                return Err(AppError::InvalidCommand(
                    "HPERSIST does not take a condition".into(),
                ));
            }
            None
        }
        TtlMode::Relative | TtlMode::Absolute => {
            let value = value.ok_or_else(|| {
                AppError::InvalidCommand("A TTL value is required for this mode".into())
            })?;
            check_field_expiry(mode, value, now_unix)?;
            Some(value)
        }
    };
    Ok(fields
        .chunks(HASH_TTL_CHUNK)
        .map(|chunk| {
            let mut command = redis::cmd(hash_ttl_command_name(mode));
            command.arg(key);
            if let Some(value) = value {
                command.arg(value);
            }
            if let Some(condition) = condition {
                command.arg(match condition {
                    TtlCondition::Nx => "NX",
                    TtlCondition::Xx => "XX",
                    TtlCondition::Gt => "GT",
                    TtlCondition::Lt => "LT",
                });
            }
            command.arg("FIELDS").arg(chunk.len()).arg(chunk);
            command
        })
        .collect())
}

/// 一块的回复 → 逐字段结局。认不出的回复码报错，不编造结局：把一个不认识的码说成 applied，
/// 界面就会告诉用户一个没发生的事实。
fn parse_hash_ttl_outcomes(
    mode: TtlMode,
    reply: redis::Value,
    expected: usize,
) -> AppResult<Vec<HashFieldTtlOutcome>> {
    let command = hash_ttl_command_name(mode);
    let unexpected =
        |what: String| AppError::RedisCommandFailed(format!("Unexpected {command} reply: {what}"));
    let items = match reply {
        redis::Value::Array(items) => items,
        other => return Err(unexpected(format!("{other:?}"))),
    };
    if items.len() != expected {
        return Err(unexpected(format!(
            "{} results for {expected} fields",
            items.len()
        )));
    }
    items
        .into_iter()
        .map(|item| {
            let code = match item {
                redis::Value::Int(code) => code,
                other => return Err(unexpected(format!("{other:?}"))),
            };
            let outcome = match (mode, code) {
                (_, -2) => HashFieldTtlOutcome::Missing,
                (_, 1) => HashFieldTtlOutcome::Applied,
                (TtlMode::Persist, -1) => HashFieldTtlOutcome::NoTtl,
                (TtlMode::Relative | TtlMode::Absolute, 0) => HashFieldTtlOutcome::ConditionNotMet,
                (TtlMode::Relative | TtlMode::Absolute, 2) => HashFieldTtlOutcome::Deleted,
                _ => return Err(unexpected(format!("code {code}"))),
            };
            Ok(outcome)
        })
        .collect()
}

/// 给若干字段设置或移除过期时间，返回逐字段结局（顺序与 `fields_base64` 一致）。
///
/// 中途某一块失败时直接报错，之前的块已经生效 —— 前端失败后整页重读。重复设置是安全的
/// （带 `NX` 的重试会把已设的报成 conditionNotMet，不会改坏）。
pub async fn set_hash_field_ttl(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    fields_base64: &[String],
    mode: TtlMode,
    value: Option<i64>,
    condition: Option<TtlCondition>,
) -> AppResult<Vec<HashFieldTtlOutcome>> {
    let key = key.as_ref();
    let fields = decode_args(fields_base64)?;
    let commands = build_hash_ttl_commands(
        mode,
        key,
        value,
        condition,
        &fields,
        super::task::current_unix_seconds(),
    )?;
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let runtime = writable_runtime(state, connection_id, hash_ttl_command_name(mode)).await?;
    capabilities::require(&runtime, CapabilityId::HashFieldTtl)?;
    let mut executor = runtime.executor.lock().await;
    let mut outcomes = Vec::with_capacity(fields.len());
    for (command, chunk) in commands.into_iter().zip(fields.chunks(HASH_TTL_CHUNK)) {
        let result = executor.query_raw(command).await;
        let reply = capabilities::guard(
            state,
            connection_id,
            &runtime,
            CapabilityId::HashFieldTtl,
            result,
        )?;
        outcomes.extend(parse_hash_ttl_outcomes(mode, reply, chunk.len())?);
    }
    Ok(outcomes)
}

/// Hash 字段的写法。保存与改名各自按能力选一条，见 doc/backend/capabilities.md「Hash 保存」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HashWritePath {
    /// `HSETEX key KEEPTTL FIELDS 1 field value`（只用于保存）。
    SetEx,
    /// 裸 `HSET`（改名是 `HSET` 新 + `HDEL` 旧）：服务端不可能有字段 TTL。
    Plain,
    /// `SET_HASH_FIELD_KEEP_TTL_SCRIPT` / `RENAME_HASH_FIELD_SCRIPT`。
    Script,
    /// 字段上可能有 TTL，又没有能保住它的写法：拒绝，**绝不退回裸 `HSET`**。
    Refuse,
}

/// 判 `hashFieldTtl` 的 **state** 而不是 `usable`：它未知时禁用，但未知的服务端上字段可能真有 TTL，
/// 只有确定不支持时裸 `HSET` 才不会清掉什么。
fn hash_save_path(
    set_ex: &Capability,
    field_ttl: &Capability,
    scripting: &Capability,
) -> HashWritePath {
    if set_ex.usable {
        HashWritePath::SetEx
    } else if field_ttl.state == CapabilityState::Unsupported {
        HashWritePath::Plain
    } else if scripting.usable {
        HashWritePath::Script
    } else {
        HashWritePath::Refuse
    }
}

/// 改名没有对应的单条命令（`HSETEX` 只能保留同一个字段自己的 TTL），能用脚本就用脚本：
/// 原子，且新字段继承旧字段的到期时刻。
fn hash_rename_path(field_ttl: &Capability, scripting: &Capability) -> HashWritePath {
    if scripting.usable {
        HashWritePath::Script
    } else if field_ttl.state == CapabilityState::Unsupported {
        HashWritePath::Plain
    } else {
        HashWritePath::Refuse
    }
}

/// 两段脚本共用的开头：读出字段 `ARGV[1]` 的到期时刻，定下之后怎么把它写回去。
///
/// - `HPEXPIRETIME` 被回「不认识这条命令」= 服务端没有字段 TTL，按没有 TTL 写。其他错误
///   （权限、`WRONGTYPE`）原样抛出 —— ACL 禁了读 TTL 却放行 `HSET` 的用户，吞掉错误照样写
///   就是静默清掉 TTL。只认 `unknown command`（Dragonfly）与 `Unknown Redis command`（Redis
///   脚本内），不单独认 `unknown`：用户名叫 unknown 的权限拒绝里也有这个词。
/// - 写回用 `HPEXPIREAT` 绝对时刻，精确到毫秒，改名也不续命。动数据之前先在原字段上按原值
///   重设一次确认它可用：脚本没有回滚，写到一半才报错会留下一个没有 TTL 的字段。
///   Dragonfly 没有 `HPEXPIREAT`，退到 `HTTL` 读剩余秒数、`HEXPIRE` 写回（它的字段 TTL 本来就是秒级）。
macro_rules! hash_field_expiry_prelude {
    () => {
        r#"
local function unknown_command(err)
  local message = string.lower(err)
  return string.find(message, 'unknown command', 1, true) ~= nil
    or string.find(message, 'unknown redis command', 1, true) ~= nil
end
local at = 0
local seconds = nil
local current = redis.pcall('HPEXPIRETIME', KEYS[1], 'FIELDS', 1, ARGV[1])
if type(current) == 'table' and current.err then
  if not unknown_command(current.err) then return current end
elseif type(current) == 'table' and type(current[1]) == 'number' then
  at = current[1]
end
if at > 0 then
  local probe = redis.pcall('HPEXPIREAT', KEYS[1], at, 'FIELDS', 1, ARGV[1])
  if type(probe) == 'table' and probe.err then
    if not unknown_command(probe.err) then return probe end
    seconds = redis.call('HTTL', KEYS[1], 'FIELDS', 1, ARGV[1])[1]
    if seconds < 1 then seconds = 1 end
  end
end
local function restore(field)
  if at <= 0 then return end
  if seconds then
    redis.call('HEXPIRE', KEYS[1], seconds, 'FIELDS', 1, field)
  else
    redis.call('HPEXPIREAT', KEYS[1], at, 'FIELDS', 1, field)
  end
end
"#
    };
}

/// `HSETEX` 不可用、字段上又可能有 TTL 时的保存：读到期时刻 → `HSET` → 写回。
/// `KEYS[1]` key，`ARGV[1]` 字段，`ARGV[2]` 值。必须是脚本，理由同 `SET_KEEP_TTL_SCRIPT`。
const SET_HASH_FIELD_KEEP_TTL_SCRIPT: &str = concat!(
    hash_field_expiry_prelude!(),
    r#"
redis.call('HSET', KEYS[1], ARGV[1], ARGV[2])
restore(ARGV[1])
return 1
"#
);

/// 改名：删旧字段、写新字段与新值，新字段继承旧字段的到期时刻。
/// `KEYS[1]` key，`ARGV[1]` 旧字段，`ARGV[2]` 新字段，`ARGV[3]` 值。
///
/// 先写新的再删旧的：旧字段是唯一一个字段时，先删会连 key 一起删掉，key 的 TTL 也就没了。
const RENAME_HASH_FIELD_SCRIPT: &str = concat!(
    hash_field_expiry_prelude!(),
    r#"
redis.call('HSET', KEYS[1], ARGV[2], ARGV[3])
restore(ARGV[2])
redis.call('HDEL', KEYS[1], ARGV[1])
return 1
"#
);

/// 写值并带上给定的过期时间：`HSETEX` 可用就一条命令，否则脚本，都不行就拒绝。
/// 调用方已经 `require` 过 `hashFieldTtl`，服务端一定有字段 TTL，所以没有裸 `HSET` 这条路。
fn hash_set_with_ttl_path(set_ex: &Capability, scripting: &Capability) -> HashWritePath {
    if set_ex.usable {
        HashWritePath::SetEx
    } else if scripting.usable {
        HashWritePath::Script
    } else {
        HashWritePath::Refuse
    }
}

/// `HSETEX` 不可用时写值并设过期时间：`HSET` → `HEXPIRE` / `HEXPIREAT`，原子执行。
/// `KEYS[1]` key，`ARGV[1]` 字段，`ARGV[2]` 值，`ARGV[3]` `EX` / `EXAT`，`ARGV[4]` 秒数 / unix 秒。
///
/// 不能拆成两条发：中间会留下一个永久字段。脚本没有回滚，所以 `HSET` 之后那一步不能失败：
/// 权限先用 `redis.acl_check_cmd` 查（Redis 7.0 起有，字段 TTL 7.4 才有，走到这里的服务端一定有它），
/// 被拒时回一条与服务端同形的 `NOPERM`，`AppError::classify` 照常点名 `HEXPIRE`；
/// 时间上限在 Rust 侧拦（`MAX_FIELD_EXPIRY_UNIX`）。
const SET_HASH_FIELD_WITH_TTL_SCRIPT: &str = r#"
local command = 'HEXPIRE'
if ARGV[3] == 'EXAT' then command = 'HEXPIREAT' end
if not redis.acl_check_cmd(command, KEYS[1], ARGV[4], 'FIELDS', '1', ARGV[1]) then
  return redis.error_reply("NOPERM this user has no permissions to run the '" .. string.lower(command) .. "' command")
end
redis.call('HSET', KEYS[1], ARGV[1], ARGV[2])
redis.call(command, KEYS[1], ARGV[4], 'FIELDS', 1, ARGV[1])
return 1
"#;

/// 带过期时间写值的那一条命令。`path` 只会是 `SetEx` 或 `Script`。
fn build_set_hash_field_with_ttl(
    path: HashWritePath,
    key: &[u8],
    field: &[u8],
    value: &[u8],
    ttl: HashFieldInitialTtl,
) -> redis::Cmd {
    let unit = match ttl.mode {
        HashFieldTtlMode::Relative => "EX",
        HashFieldTtlMode::Absolute => "EXAT",
    };
    if path == HashWritePath::SetEx {
        let mut command = redis::cmd("HSETEX");
        command
            .arg(key)
            .arg(unit)
            .arg(ttl.value)
            .arg("FIELDS")
            .arg(1)
            .arg(field)
            .arg(value);
        command
    } else {
        let mut command = redis::cmd("EVAL");
        command
            .arg(SET_HASH_FIELD_WITH_TTL_SCRIPT)
            .arg(1)
            .arg(key)
            .arg(field)
            .arg(value)
            .arg(unit)
            .arg(ttl.value);
        command
    }
}

/// 新增字段时值与过期时间一起原子写下，以给定的过期时间覆盖字段原有的。
async fn set_hash_field_with_ttl(
    state: &AppState,
    connection_id: &str,
    key: &[u8],
    field: Vec<u8>,
    value: Vec<u8>,
    ttl: HashFieldInitialTtl,
) -> AppResult<()> {
    let mode = match ttl.mode {
        HashFieldTtlMode::Relative => TtlMode::Relative,
        HashFieldTtlMode::Absolute => TtlMode::Absolute,
    };
    check_field_expiry(mode, ttl.value, super::task::current_unix_seconds())?;
    let runtime = writable_runtime(state, connection_id, "HSET").await?;
    capabilities::require(&runtime, CapabilityId::HashFieldTtl)?;
    let scripting = runtime.capability(CapabilityId::Scripting);
    let path = hash_set_with_ttl_path(&runtime.capability(CapabilityId::HashSetEx), &scripting);
    let guarded_by = match path {
        HashWritePath::SetEx => CapabilityId::HashSetEx,
        HashWritePath::Script => CapabilityId::Scripting,
        HashWritePath::Plain | HashWritePath::Refuse => {
            return Err(keep_ttl_refusal(
                ErrorCode::HashTtlWriteUnavailable,
                scripting,
            ));
        }
    };
    let command = build_set_hash_field_with_ttl(path, key, &field, &value, ttl);
    let mut executor = runtime.executor.lock().await;
    let result = executor.query_raw(command).await;
    capabilities::guard(state, connection_id, &runtime, guarded_by, result)?;
    Ok(())
}

/// 保存（也用于新增）只更新值，原样保留该字段原有的过期时间 —— 覆盖字段值的 `HSET` 会清掉
/// 字段 TTL（Redis 7.4+ / Valkey 9 / Dragonfly）。路径见 `hash_save_path`。
///
/// 带 `ttl` 时（新增字段时设过期时间）改为写值并以给定的过期时间覆盖原有的，见 `set_hash_field_with_ttl`；
/// 它要求 `hashFieldTtl` 可用。
pub async fn set_hash_field(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    field_base64: &str,
    value_base64: &str,
    ttl: Option<HashFieldInitialTtl>,
) -> AppResult<()> {
    let key = key.as_ref();
    if let Some(ttl) = ttl {
        let field = decode_arg(field_base64)?;
        let value = decode_arg(value_base64)?;
        return set_hash_field_with_ttl(state, connection_id, key, field, value, ttl).await;
    }
    let field = decode_arg(field_base64)?;
    let value = decode_arg(value_base64)?;
    let runtime = writable_runtime(state, connection_id, "HSET").await?;
    let scripting = runtime.capability(CapabilityId::Scripting);
    let path = hash_save_path(
        &runtime.capability(CapabilityId::HashSetEx),
        &runtime.capability(CapabilityId::HashFieldTtl),
        &scripting,
    );
    let mut executor = runtime.executor.lock().await;

    match path {
        HashWritePath::SetEx => {
            let mut command = redis::cmd("HSETEX");
            command
                .arg(key)
                .arg("KEEPTTL")
                .arg("FIELDS")
                .arg(1)
                .arg(field)
                .arg(value);
            let result = executor.query_raw(command).await;
            capabilities::guard(
                state,
                connection_id,
                &runtime,
                CapabilityId::HashSetEx,
                result,
            )?;
        }
        HashWritePath::Plain => {
            let mut command = redis::cmd("HSET");
            command.arg(key).arg(field).arg(value);
            executor.query_raw(command).await?;
        }
        HashWritePath::Script => {
            let mut command = redis::cmd("EVAL");
            command
                .arg(SET_HASH_FIELD_KEEP_TTL_SCRIPT)
                .arg(1)
                .arg(key)
                .arg(field)
                .arg(value);
            let result = executor.query_raw(command).await;
            capabilities::guard(
                state,
                connection_id,
                &runtime,
                CapabilityId::Scripting,
                result,
            )?;
        }
        HashWritePath::Refuse => {
            return Err(keep_ttl_refusal(
                ErrorCode::HashKeepTtlUnavailable,
                scripting,
            ));
        }
    }
    Ok(())
}

/// 字段改名：原子地删除旧字段、写入新字段与新值，新字段继承旧字段的**绝对**到期时刻
/// （改名不续命）。一个用户动作一个命令 —— 前端分开发 `HDEL` 与 `HSET` 会丢 TTL，
/// 第二条失败还会丢字段。路径见 `hash_rename_path`。
pub async fn rename_hash_field(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    old_field_base64: &str,
    new_field_base64: &str,
    value_base64: &str,
) -> AppResult<()> {
    let key = key.as_ref();
    let old_field = decode_arg(old_field_base64)?;
    let new_field = decode_arg(new_field_base64)?;
    if old_field == new_field {
        // 脚本先写新的再删旧的，同名时会把刚写的删掉；同名就是保存
        return set_hash_field(
            state,
            connection_id,
            key,
            new_field_base64,
            value_base64,
            None,
        )
        .await;
    }
    let value = decode_arg(value_base64)?;
    let runtime = writable_runtime(state, connection_id, "HSET").await?;
    let scripting = runtime.capability(CapabilityId::Scripting);
    let path = hash_rename_path(&runtime.capability(CapabilityId::HashFieldTtl), &scripting);
    let mut executor = runtime.executor.lock().await;

    match path {
        HashWritePath::Script => {
            let mut command = redis::cmd("EVAL");
            command
                .arg(RENAME_HASH_FIELD_SCRIPT)
                .arg(1)
                .arg(key)
                .arg(old_field)
                .arg(new_field)
                .arg(value);
            let result = executor.query_raw(command).await;
            capabilities::guard(
                state,
                connection_id,
                &runtime,
                CapabilityId::Scripting,
                result,
            )?;
        }
        HashWritePath::Plain => {
            // 不是原子的，顺序同脚本：先写新的，第二条失败时多出一个字段而不是少一个
            let mut set = redis::cmd("HSET");
            set.arg(key).arg(new_field).arg(value);
            executor.query_raw(set).await?;
            let mut delete = redis::cmd("HDEL");
            delete.arg(key).arg(old_field);
            executor.query_raw(delete).await?;
        }
        HashWritePath::SetEx | HashWritePath::Refuse => {
            return Err(keep_ttl_refusal(
                ErrorCode::HashRenameUnavailable,
                scripting,
            ));
        }
    }
    Ok(())
}

pub async fn delete_hash_fields(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    fields_base64: &[String],
) -> AppResult<u64> {
    let key = key.as_ref();
    let fields = decode_args(fields_base64)?;
    if fields.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "HDEL").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("HDEL");
    command.arg(key);
    for field in fields {
        command.arg(field);
    }
    let value = executor.query_raw(command).await?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::values::test_support::arg_bytes;

    fn cap(state: CapabilityState, usable: bool) -> Capability {
        Capability {
            state,
            usable,
            reason: crate::services::capabilities::CapabilityReason::ProbeUnavailable,
        }
    }

    #[test]
    fn hash_save_never_falls_back_to_a_plain_hset_that_could_clear_a_field_ttl() {
        use CapabilityState::{Supported, Unknown, Unsupported};
        use HashWritePath::{Plain, Refuse, Script, SetEx};
        let yes = |state| cap(state, true);
        let no = |state| cap(state, false);
        // (hashSetEx, hashFieldTtl, scripting) → 路径
        let cases = [
            // Redis 8 / Valkey 9；Dragonfly（hashSetEx 未知时允许）
            (yes(Supported), yes(Supported), yes(Supported), SetEx),
            (yes(Unknown), no(Unsupported), yes(Supported), SetEx),
            // Redis 7.4：有字段 TTL、没有 HSETEX
            (no(Unsupported), yes(Supported), yes(Supported), Script),
            (no(Unsupported), yes(Supported), no(Unsupported), Refuse),
            // Redis 7.2 及以下 / Valkey 8：字段上不可能有 TTL，脚本可不可用都无所谓
            (no(Unsupported), no(Unsupported), yes(Supported), Plain),
            (no(Unsupported), no(Unsupported), no(Unsupported), Plain),
            // 字段 TTL 未知（usable 为 false）不等于不支持：照样要保住可能存在的 TTL
            (no(Unsupported), no(Unknown), yes(Unknown), Script),
            (no(Unsupported), no(Unknown), no(Unsupported), Refuse),
        ];
        for (set_ex, field_ttl, scripting, expected) in cases {
            assert_eq!(
                hash_save_path(&set_ex, &field_ttl, &scripting),
                expected,
                "setEx={:?} fieldTtl={:?} scripting={:?}",
                set_ex.state,
                field_ttl.state,
                scripting.state
            );
        }
    }

    #[test]
    fn hash_rename_prefers_the_atomic_script_and_refuses_when_a_ttl_could_be_lost() {
        use CapabilityState::{Supported, Unknown, Unsupported};
        use HashWritePath::{Plain, Refuse, Script};
        let cases = [
            (cap(Supported, true), cap(Supported, true), Script),
            (cap(Unsupported, false), cap(Supported, true), Script),
            (cap(Unsupported, false), cap(Unsupported, false), Plain),
            (cap(Supported, true), cap(Unsupported, false), Refuse),
            (cap(Unknown, false), cap(Unsupported, false), Refuse),
        ];
        for (field_ttl, scripting, expected) in cases {
            assert_eq!(hash_rename_path(&field_ttl, &scripting), expected);
        }
    }

    /* ── Hash 字段 TTL ── */

    const NOW: i64 = 1_700_000_000;

    fn args_text(command: &redis::Cmd) -> Vec<String> {
        arg_bytes(command)
            .iter()
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
            .collect()
    }

    fn fields(names: &[&str]) -> Vec<Vec<u8>> {
        names.iter().map(|name| name.as_bytes().to_vec()).collect()
    }

    #[test]
    fn hash_ttl_commands_put_the_condition_before_fields() {
        let both = fields(&["a", "b"]);
        let relative =
            build_hash_ttl_commands(TtlMode::Relative, b"h", Some(60), None, &both, NOW).unwrap();
        assert_eq!(relative.len(), 1);
        assert_eq!(
            args_text(&relative[0]),
            ["HEXPIRE", "h", "60", "FIELDS", "2", "a", "b"]
        );

        for (condition, flag) in [
            (TtlCondition::Nx, "NX"),
            (TtlCondition::Xx, "XX"),
            (TtlCondition::Gt, "GT"),
            (TtlCondition::Lt, "LT"),
        ] {
            let at = NOW + 3600;
            let commands = build_hash_ttl_commands(
                TtlMode::Absolute,
                b"h",
                Some(at),
                Some(condition),
                &both,
                NOW,
            )
            .unwrap();
            assert_eq!(
                args_text(&commands[0]),
                [
                    "HEXPIREAT",
                    "h",
                    &at.to_string(),
                    flag,
                    "FIELDS",
                    "2",
                    "a",
                    "b"
                ]
            );
        }

        // HPERSIST 不带值：传了也不发
        let persist =
            build_hash_ttl_commands(TtlMode::Persist, b"h", Some(60), None, &both, NOW).unwrap();
        assert_eq!(
            args_text(&persist[0]),
            ["HPERSIST", "h", "FIELDS", "2", "a", "b"]
        );
    }

    #[test]
    fn hash_ttl_fields_are_raw_bytes_and_split_into_chunks_of_a_thousand() {
        let binary = vec![vec![0x1f, 0x8b, 0x08]];
        let command =
            build_hash_ttl_commands(TtlMode::Persist, b"h", None, None, &binary, NOW).unwrap();
        assert_eq!(
            arg_bytes(&command[0]).last().unwrap(),
            &vec![0x1f, 0x8b, 0x08]
        );

        let many: Vec<Vec<u8>> = (0..2_500).map(|i| i.to_string().into_bytes()).collect();
        let commands =
            build_hash_ttl_commands(TtlMode::Relative, b"h", Some(60), None, &many, NOW).unwrap();
        assert_eq!(commands.len(), 3);
        let counts: Vec<String> = commands.iter().map(|c| args_text(c)[4].clone()).collect();
        assert_eq!(counts, ["1000", "1000", "500"]);
        let last = args_text(&commands[2]);
        assert_eq!(last[5], "2000");
        assert_eq!(last.last().unwrap(), "2499");

        assert!(
            build_hash_ttl_commands(TtlMode::Relative, b"h", Some(60), None, &[], NOW)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn hash_ttl_refuses_shapes_that_would_delete_or_cannot_be_sent() {
        let one = fields(&["a"]);
        let refused = [
            // HPERSIST 没有条件
            (TtlMode::Persist, None, Some(TtlCondition::Nx)),
            // 缺值
            (TtlMode::Relative, None, None),
            (TtlMode::Absolute, None, None),
            // 等于立刻删除
            (TtlMode::Relative, Some(0), None),
            (TtlMode::Relative, Some(-5), None),
            (TtlMode::Absolute, Some(NOW), None),
            (TtlMode::Absolute, Some(NOW - 1), None),
            // 超出服务端的上限：脚本路径上会在 HSET 之后才报错
            (TtlMode::Absolute, Some(MAX_FIELD_EXPIRY_UNIX + 1), None),
            (
                TtlMode::Relative,
                Some(MAX_FIELD_EXPIRY_UNIX - NOW + 1),
                None,
            ),
            (TtlMode::Relative, Some(i64::MAX), None),
        ];
        for (mode, value, condition) in refused {
            let result = build_hash_ttl_commands(mode, b"h", value, condition, &one, NOW);
            assert!(
                matches!(
                    result.as_ref().map_err(AppError::code),
                    Err(ErrorCode::InvalidCommand
                        | ErrorCode::TtlRelativeTooShort
                        | ErrorCode::TtlAbsoluteInPast
                        | ErrorCode::TtlFieldTooFar)
                ),
                "{mode:?} {value:?} {condition:?} should be refused"
            );
        }
        // 边界本身是合法的
        for (mode, value) in [
            (TtlMode::Relative, 1),
            (TtlMode::Absolute, NOW + 1),
            (TtlMode::Absolute, MAX_FIELD_EXPIRY_UNIX),
        ] {
            assert!(build_hash_ttl_commands(mode, b"h", Some(value), None, &one, NOW).is_ok());
        }
    }

    fn ints(codes: &[i64]) -> redis::Value {
        redis::Value::Array(codes.iter().map(|code| redis::Value::Int(*code)).collect())
    }

    #[test]
    fn hash_ttl_reply_codes_map_per_command_family() {
        use HashFieldTtlOutcome::{Applied, ConditionNotMet, Deleted, Missing, NoTtl};
        for mode in [TtlMode::Relative, TtlMode::Absolute] {
            assert_eq!(
                parse_hash_ttl_outcomes(mode, ints(&[-2, 0, 1, 2]), 4).unwrap(),
                [Missing, ConditionNotMet, Applied, Deleted]
            );
            // -1 不是 HEXPIRE 的回复码
            assert!(parse_hash_ttl_outcomes(mode, ints(&[-1]), 1).is_err());
        }
        assert_eq!(
            parse_hash_ttl_outcomes(TtlMode::Persist, ints(&[-2, -1, 1]), 3).unwrap(),
            [Missing, NoTtl, Applied]
        );
        // 0 / 2 不是 HPERSIST 的回复码
        assert!(parse_hash_ttl_outcomes(TtlMode::Persist, ints(&[0]), 1).is_err());
        assert!(parse_hash_ttl_outcomes(TtlMode::Persist, ints(&[2]), 1).is_err());
    }

    #[test]
    fn a_malformed_hash_ttl_reply_is_an_error_not_a_made_up_outcome() {
        // 长度对不上
        assert!(parse_hash_ttl_outcomes(TtlMode::Relative, ints(&[1]), 2).is_err());
        // 不是数组、有一格不是整数
        assert!(parse_hash_ttl_outcomes(TtlMode::Relative, redis::Value::Int(1), 1).is_err());
        let mixed = redis::Value::Array(vec![redis::Value::Int(1), redis::Value::Nil]);
        assert!(parse_hash_ttl_outcomes(TtlMode::Relative, mixed, 2).is_err());
    }

    #[test]
    fn hash_ttl_outcomes_serialize_as_the_camel_case_wire_values() {
        let wire = serde_json::to_value([
            HashFieldTtlOutcome::Applied,
            HashFieldTtlOutcome::Deleted,
            HashFieldTtlOutcome::Missing,
            HashFieldTtlOutcome::ConditionNotMet,
            HashFieldTtlOutcome::NoTtl,
        ])
        .unwrap();
        assert_eq!(
            wire,
            serde_json::json!(["applied", "deleted", "missing", "conditionNotMet", "noTtl"])
        );
    }

    #[test]
    fn httl_sends_one_command_for_the_page_with_raw_field_bytes() {
        let page = vec![b"a".to_vec(), vec![0xff, 0x00]];
        let command = build_httl(b"h", &page);
        assert_eq!(
            arg_bytes(&command),
            [
                b"HTTL".to_vec(),
                b"h".to_vec(),
                b"FIELDS".to_vec(),
                b"2".to_vec(),
                b"a".to_vec(),
                vec![0xff, 0x00]
            ]
        );
    }

    #[test]
    fn page_ttls_are_all_or_nothing() {
        assert_eq!(
            parse_field_ttls(ints(&[-1, 30, -2]), 3),
            Some(vec![-1, 30, -2])
        );
        assert_eq!(parse_field_ttls(ints(&[-1, 30]), 3), None);
        assert_eq!(parse_field_ttls(redis::Value::Nil, 1), None);
        let mixed = redis::Value::Array(vec![redis::Value::Int(5), redis::Value::Nil]);
        assert_eq!(parse_field_ttls(mixed, 2), None);
    }

    #[test]
    fn initial_ttl_deserializes_the_camel_case_wire_shape() {
        let ttl: HashFieldInitialTtl = serde_json::from_value(
            serde_json::json!({ "mode": "absolute", "value": 1_800_000_000 }),
        )
        .unwrap();
        assert_eq!(
            ttl,
            HashFieldInitialTtl {
                mode: HashFieldTtlMode::Absolute,
                value: 1_800_000_000
            }
        );
        // 初始过期时间没有 persist：「不过期」就是不传
        assert!(serde_json::from_value::<HashFieldInitialTtl>(
            serde_json::json!({ "mode": "persist", "value": 0 })
        )
        .is_err());
    }

    #[test]
    fn a_field_with_ttl_is_written_by_hsetex_or_the_script_never_a_plain_hset() {
        use CapabilityState::{Supported, Unknown, Unsupported};
        use HashWritePath::{Refuse, Script, SetEx};
        let cases = [
            // Redis 8 / Valkey 9
            (cap(Supported, true), cap(Supported, true), SetEx),
            // Redis 7.4
            (cap(Unsupported, false), cap(Supported, true), Script),
            (cap(Unknown, true), cap(Unsupported, false), SetEx),
            (cap(Unsupported, false), cap(Unsupported, false), Refuse),
        ];
        for (set_ex, scripting, expected) in cases {
            assert_eq!(hash_set_with_ttl_path(&set_ex, &scripting), expected);
        }

        let relative = HashFieldInitialTtl {
            mode: HashFieldTtlMode::Relative,
            value: 60,
        };
        let hsetex = build_set_hash_field_with_ttl(SetEx, b"h", b"f", b"v", relative);
        assert_eq!(
            args_text(&hsetex),
            ["HSETEX", "h", "EX", "60", "FIELDS", "1", "f", "v"]
        );
        let absolute = HashFieldInitialTtl {
            mode: HashFieldTtlMode::Absolute,
            value: NOW + 60,
        };
        let hsetex = build_set_hash_field_with_ttl(SetEx, b"h", b"f", b"v", absolute);
        assert_eq!(args_text(&hsetex)[2..4], ["EXAT", &(NOW + 60).to_string()]);

        let script = build_set_hash_field_with_ttl(Script, b"h", b"f", b"v", absolute);
        let args = args_text(&script);
        assert_eq!(args[0], "EVAL");
        assert_eq!(args[1], SET_HASH_FIELD_WITH_TTL_SCRIPT);
        assert_eq!(
            args[2..],
            ["1", "h", "f", "v", "EXAT", &(NOW + 60).to_string()]
        );
    }
}

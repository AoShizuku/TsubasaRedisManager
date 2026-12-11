//! 按类型划分的语义化取值 / 写入命令。
//!
//! 这一层的存在理由见 `doc/backend/ipc-contract.md`：v0.1 里前端自己拼
//! `HSCAN` / `LRANGE` / `ZRANGE … WITHSCORES` / `XRANGE`，于是 RESP2 与 RESP3 的
//! 形状差异、三种分页语义、集群路由全都泄漏进了 Vue 组件。
//!
//! **参数形状按每种类型真实的分页语义设计，不做统一抽象**：
//!   - Hash / Set   游标（无序、可能重复、`COUNT` 是提示不是保证）
//!   - List / ZSet  下标区间（有序、精确 —— SCAN 家族给不了顺序）
//!   - Stream       ID 区间（开闭语义特殊）
//!
//! 硬塞进一个签名就会退化成一个大 union，这正是 `redis_get_key_detail`
//! 撑不起来、只能删掉的原因。

use super::{json, task};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::RedisText;
use crate::services::capabilities::{Capability, CapabilityId};
use crate::services::executor::RedisExecutor;
use crate::services::redis_values::{optional_bytes, text_from_bytes, text_from_bytes_limited};
use base64::{engine::general_purpose, Engine as _};
use serde::{Deserialize, Serialize};

pub use super::clone_task::{get_clone_task, start_clone_task};
pub use super::key_write::{
    clone_key, create_key, key_exists, CreateKeyValue, KeyExpiry, KeyWriteResult,
};

mod bitmap;
mod full_value;
mod hash;
mod hyperloglog;
mod key;
mod list;
mod server;
mod set;
mod stream;
mod stream_groups;
mod stream_pel;
mod stream_write;
mod string;
mod zset;

pub use bitmap::{
    bitcount, bitpos, byte_chunks, get_string_range, set_bit, BitposResult, StringRange,
    BITMAP_CHUNK_BYTES, BITPOS_SCAN_LIMIT, SETBIT_MAX_OFFSET, STRING_RANGE_MAX_LENGTH,
};
pub use full_value::{get_full_value, ValueRef};
pub use hash::{
    delete_hash_fields, get_hash_entries, hash_ttl_command_name, rename_hash_field, set_hash_field,
    set_hash_field_ttl, HashFieldInitialTtl, HashFieldTtlMode, HashFieldTtlOutcome,
};
pub use hyperloglog::{add_hll_elements, get_hll_count, inspect_hll};
pub use key::{build_ttl_command, delete_keys, rename_key, set_key_ttl, ttl_command_name};
pub use list::{delete_list_item, get_list_range, push_list_item, set_list_item};
pub use server::{get_database_list, get_server_memory, DatabaseInfo, ServerMemory};
pub use set::{add_set_members, delete_set_members, get_set_members};
pub use stream::get_stream_entries;
pub use stream_groups::{
    get_stream_consumers, get_stream_groups, get_stream_pending, get_stream_pending_summary,
    stream_create_group, stream_delete_consumer, stream_destroy_group, stream_set_group_id,
};
pub use stream_pel::{
    stream_ack, stream_autoclaim, stream_claim, stream_nack, StreamAutoclaimResult, StreamNackMode,
};
pub use stream_write::{
    stream_ack_delete, stream_add, stream_delete, stream_delete_ex, stream_trim,
    StreamDeleteOutcome, StreamFieldInput, StreamRefPolicy, StreamTrimStrategy,
};
pub use string::{get_string_value, set_string_value};
pub use zset::{add_zset_member, delete_zset_members, get_zset_range};

/// 集合成员的单条截断上限。
///
/// 比 STRING 的上限小得多：一页 200 条，每条都按 256 KB 算，
/// 一页就是 50 MB。真要看完整值就点开那一行的详情，在抽屉里重取 ——
/// 那条路径是 `get_full_value`；Set / ZSet 成员没有定位符，重取不了。
/// 见 `doc/backend/ipc-contract.md`「完整值重取」。
pub(crate) const MEMBER_VALUE_LIMIT: usize = 64 * 1024;

/// 按定位符重取单个完整值时的截断上限。
///
/// `codec.rs` 的 `MAX_CODEC_PAYLOAD_BYTES` 是 20 MB，但 base64 后膨胀 33%
/// → 27 MB 过 IPC 会卡。8 MB 覆盖绝大多数真实的序列化值，base64 后约 11 MB
/// 还能接受。
///
/// **它只服务显式请求**（用户点了抽屉横幅上的「加载完整值」），
/// 绝不是把 `MEMBER_VALUE_LIMIT` 直接放大 —— 每打开一个 key 就搬 8 MB 是灾难。
pub(crate) const FULL_VALUE_LIMIT: usize = 8 * 1024 * 1024;

/* ── 返回形状 ─────────────────────────────────────────── */

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HashEntry {
    pub field: RedisText,
    pub value: RedisText,
    /// 字段剩余秒数（`HTTL`）：-1 不过期，-2 是 `HSCAN` 与 `HTTL` 之间字段已经消失。
    /// 只有 Hash 分页在 `hashFieldTtl` 可用时才取；`None` = 没取（不支持，或这一页取失败）。
    /// Stream 条目的字段对复用这个形状，永远是 `None`，不序列化。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl: Option<i64>,
}

/// 游标分页的一页。`completed` 是游标回到 0，不是"取够了"。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HashPage {
    pub entries: Vec<HashEntry>,
    pub cursor: String,
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberPage {
    pub members: Vec<RedisText>,
    pub cursor: String,
    pub completed: bool,
}

/// 下标分页的一页。带 `total` 是因为下标分页需要知道边界在哪 ——
/// 游标分页靠 cursor 回零判断结束，下标分页靠长度。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListPage {
    pub items: Vec<RedisText>,
    /// 本页第一条在整个列表中的下标，用来显示行号。
    pub start: i64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZSetMember {
    pub member: RedisText,
    /// 分数按**字符串**回传：Redis 的分数是 double，`inf` / `-inf` 是合法值，
    /// 而 JSON 装不下它们。原样给出去，也符合"把 Redis 的真相摊给你看"。
    pub score: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZSetPage {
    pub members: Vec<ZSetMember>,
    pub start: i64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamEntry {
    pub id: String,
    pub fields: Vec<HashEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPage {
    pub entries: Vec<StreamEntry>,
    pub total: u64,
}

/// `XINFO GROUPS` 的一行。
///
/// 组名、消费者名是任意字节，而且要原样发回服务端（`groupBase64` / `consumerBase64`），
/// 所以读侧一律 `RedisText`、不截断 —— 与 Hash 字段名同一条规矩。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamGroup {
    pub name: RedisText,
    pub consumers: u64,
    pub pending: u64,
    pub last_delivered_id: String,
    /// 组读到的逻辑计数（`entries-read`）。回复里有才填，不按版本号判断（7.0 起才有）；
    /// 服务端算不出时回 nil，同样是 `None`。
    pub entries_read: Option<u64>,
    /// 还没投递给这个组的条目数（`lag`）。同上，服务端算不出时回 nil。
    pub lag: Option<u64>,
}

/// `XINFO CONSUMERS` 的一行。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamConsumer {
    pub name: RedisText,
    pub pending: u64,
    /// `idle` 原值。7.2 起是「距上次尝试交互」（读到空也算），之前是「距上次被投递」——
    /// 同一个字段名，含义随服务端变，界面不要替它解释成同一件事。
    pub idle_ms: i64,
    /// `inactive`（7.2 起才有）：距上次**成功**交互（真的读到或认领到消息）。
    /// 回复里没有是 `None`；`-1` 是服务端说「从未成功交互过」。
    pub inactive_ms: Option<i64>,
}

/// `XPENDING key group` 的汇总形式。PEL 为空时服务端回 `[0, nil, nil, nil]`。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPendingSummary {
    pub count: u64,
    pub min_id: Option<String>,
    pub max_id: Option<String>,
    pub consumers: Vec<StreamPendingConsumer>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPendingConsumer {
    pub name: RedisText,
    pub count: u64,
}

/// `XPENDING` 扩展形式的一行。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPendingEntry {
    pub id: String,
    pub consumer: RedisText,
    /// 闲置毫秒数。被 `XNACK` 释放、还没被人认领的是 -1（最后投递时间被置 0）。
    pub idle_ms: i64,
    /// 投递次数。可能是 `i64::MAX`（`XNACK FATAL` 的标记），超出 JS 的安全整数。
    pub deliveries: u64,
}

/// `redis_get_stream_pending` 的一页。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPendingPage {
    pub entries: Vec<StreamPendingEntry>,
    /// 这次扫描到的最后一个 ID：下一页以 `(next` 为 `start` 接着读。区间已经扫完时为 `None`。
    ///
    /// 按闲置筛选时它不一定是 `entries` 的最后一条：扫描量到上限、却没凑满一页时，
    /// 页可能是空的而 `next` 不是 —— 没读完与读完了不能靠「这页满没满」来判断。
    pub next: Option<String>,
}

/// PEL 明细的一次查询。筛选（持有者、最小闲置）与区间一起变，所以打成一个参数。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPendingQuery {
    /// 与条目分页同一个语义：`-` / `+` / ID，`(` 前缀是开区间。
    pub start: String,
    pub end: String,
    pub count: usize,
    /// 只看这个消费者持有的（服务端筛：`XPENDING` 的 `consumer` 参数）。
    #[serde(default)]
    pub consumer_base64: Option<String>,
    /// 只看闲置至少这么久的。由后端逐批读出后自己筛，**不发** `XPENDING … IDLE`，
    /// 见 `get_stream_pending`。0 与不给等价。
    #[serde(default)]
    pub min_idle_ms: Option<u64>,
}

/* ── 参数解码 ─────────────────────────────────────────── */

/// 写入的值一律以 base64 字节传进来。
///
/// 不是为了好看：Redis 的值是任意字节，而 JSON 字符串装不下非 UTF-8 序列。
/// 用文本传参会让"把一个 gzip 值原样写回去"这件事从一开始就不可能。
/// 保留 TTL 的写法都走不通时的拒绝。cause 是 `scripting` 为什么不可用，前端把它接在句子后面。
pub(crate) fn keep_ttl_refusal(code: ErrorCode, scripting: Capability) -> AppError {
    let cause = AppError::CapabilityUnsupported {
        capability: CapabilityId::Scripting,
        reason: Some(scripting.reason),
        detail: None,
    };
    AppError::coded(code).cause(&cause).into()
}

fn decode_arg(base64_value: &str) -> AppResult<Vec<u8>> {
    general_purpose::STANDARD
        .decode(base64_value)
        .map_err(|error| AppError::InvalidCommand(format!("Invalid base64 argument: {error}")))
}

fn decode_args(values: &[String]) -> AppResult<Vec<Vec<u8>>> {
    values.iter().map(|value| decode_arg(value)).collect()
}

/* ── 回复解析 ─────────────────────────────────────────── */

/// SCAN 家族的回复：`[cursor, [elements…]]`。
/// cursor 在 RESP2 下是 bulk string，RESP3 下可能是整数 —— 这里一并吃掉。
fn parse_scan_reply(value: redis::Value) -> AppResult<(String, Vec<redis::Value>)> {
    let redis::Value::Array(mut parts) = value else {
        return Err(AppError::RedisCommandFailed(
            "SCAN reply is not an array".into(),
        ));
    };
    if parts.len() < 2 {
        return Err(AppError::RedisCommandFailed(
            "SCAN reply is missing the cursor or the element list".into(),
        ));
    }
    let elements = match parts.remove(1) {
        redis::Value::Array(items) => items,
        redis::Value::Set(items) => items,
        other => vec![other],
    };
    let cursor = match parts.remove(0) {
        redis::Value::BulkString(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        redis::Value::SimpleString(text) => text,
        redis::Value::Int(number) => number.to_string(),
        _ => "0".to_string(),
    };
    Ok((cursor, elements))
}

/// 展平成一维数组。RESP3 下 HGETALL / ZRANGE 可能回成对数组或 map，
/// RESP2 下是扁平的 —— 前端曾用 `Array.isArray(reply[0])` 嗅探这件事。
fn flatten_pairs(items: Vec<redis::Value>) -> Vec<redis::Value> {
    let mut out = Vec::with_capacity(items.len() * 2);
    for item in items {
        match item {
            redis::Value::Array(mut pair) if pair.len() == 2 => {
                out.push(pair.remove(0));
                out.push(pair.remove(0));
            }
            other => out.push(other),
        }
    }
    out
}

fn as_map_entries(value: redis::Value) -> Vec<redis::Value> {
    match value {
        redis::Value::Map(entries) => {
            let mut out = Vec::with_capacity(entries.len() * 2);
            for (key, value) in entries {
                out.push(key);
                out.push(value);
            }
            out
        }
        redis::Value::Array(items) => flatten_pairs(items),
        redis::Value::Set(items) => flatten_pairs(items),
        redis::Value::Nil => Vec::new(),
        other => vec![other],
    }
}

fn member_text(value: Option<&redis::Value>) -> RedisText {
    optional_bytes(value)
        .map(|bytes| text_from_bytes_limited(&bytes, MEMBER_VALUE_LIMIT))
        .unwrap_or_default()
}

fn short_text(value: Option<&redis::Value>) -> RedisText {
    optional_bytes(value)
        .map(|bytes| text_from_bytes(&bytes))
        .unwrap_or_default()
}

fn plain_string(value: Option<&redis::Value>) -> String {
    optional_bytes(value)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

fn pairs_to_entries(items: Vec<redis::Value>) -> Vec<HashEntry> {
    let mut entries = Vec::with_capacity(items.len() / 2);
    let mut index = 0;
    while index + 1 < items.len() {
        entries.push(HashEntry {
            field: short_text(items.get(index)),
            value: member_text(items.get(index + 1)),
            ttl: None,
        });
        index += 2;
    }
    entries
}

async fn count_of(executor: &mut RedisExecutor, command: &str, key: &[u8]) -> AppResult<u64> {
    let mut size = redis::cmd(command);
    size.arg(key);
    let value = executor.query_raw(size).await?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

#[cfg(test)]
mod test_support {
    use crate::error::{AppError, AppResult};

    pub(super) fn bulk(bytes: &[u8]) -> redis::Value {
        redis::Value::BulkString(bytes.to_vec())
    }

    pub(super) fn write_fault(result: AppResult<redis::Cmd>) -> String {
        result.expect_err("should fail").payload().code
    }

    pub(super) fn arg_bytes(command: &redis::Cmd) -> Vec<Vec<u8>> {
        command
            .args_iter()
            .map(|arg| match arg {
                redis::Arg::Simple(bytes) => bytes.to_vec(),
                _ => Vec::new(),
            })
            .collect()
    }

    pub(super) fn command_failed(detail: &str) -> AppError {
        AppError::RedisCommandFailed(detail.into())
    }

    pub(super) fn int_arg(payload: &crate::error::AppErrorPayload, name: &str) -> Option<i64> {
        match payload.args.get(name) {
            Some(crate::error::ErrorArg::Int(value)) => Some(*value),
            _ => None,
        }
    }

    /// 中途失败：原错误整个进 cause，不拼进 detail。
    pub(super) fn assert_cause_is_the_timeout(payload: &crate::error::AppErrorPayload) {
        assert_eq!(payload.detail, None);
        let cause = payload
            .cause
            .as_ref()
            .expect("the original error is the cause");
        assert_eq!(cause.code, "redis.command_failed");
        assert_eq!(cause.detail.as_deref(), Some("timed out"));
    }

    pub(super) fn ids(count: usize) -> Vec<String> {
        (0..count).map(|index| format!("{index}-0")).collect()
    }

    pub(super) fn packed(command: &redis::Cmd) -> String {
        String::from_utf8_lossy(&command.get_packed_command()).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_entry_without_ttl_omits_the_field_on_the_wire() {
        let entry = HashEntry {
            field: text_from_bytes(b"f"),
            value: text_from_bytes(b"v"),
            ttl: None,
        };
        let wire = serde_json::to_value(&entry).unwrap();
        assert!(wire.get("ttl").is_none(), "{wire}");
        let with = HashEntry {
            ttl: Some(-1),
            ..entry
        };
        assert_eq!(serde_json::to_value(&with).unwrap()["ttl"], -1);
    }

    #[test]
    fn parses_resp2_scan_reply() {
        let value = redis::Value::Array(vec![
            redis::Value::BulkString(b"17".to_vec()),
            redis::Value::Array(vec![
                redis::Value::BulkString(b"field".to_vec()),
                redis::Value::BulkString(b"value".to_vec()),
            ]),
        ]);
        let (cursor, items) = parse_scan_reply(value).expect("scan reply should parse");
        assert_eq!(cursor, "17");
        assert_eq!(items.len(), 2);
    }

    /// RESP3 下游标是整数而不是 bulk string。
    #[test]
    fn parses_resp3_integer_cursor() {
        let value = redis::Value::Array(vec![
            redis::Value::Int(42),
            redis::Value::Array(vec![redis::Value::BulkString(b"a".to_vec())]),
        ]);
        let (cursor, _) = parse_scan_reply(value).expect("scan reply should parse");
        assert_eq!(cursor, "42");
    }

    /// 这正是前端曾经用 `Array.isArray(reply[0])` 嗅探的那件事。
    #[test]
    fn flattens_resp3_pair_arrays_like_resp2_flat_arrays() {
        let paired = redis::Value::Array(vec![redis::Value::Array(vec![
            redis::Value::BulkString(b"member".to_vec()),
            redis::Value::BulkString(b"1.5".to_vec()),
        ])]);
        let flat = redis::Value::Array(vec![
            redis::Value::BulkString(b"member".to_vec()),
            redis::Value::BulkString(b"1.5".to_vec()),
        ]);
        assert_eq!(as_map_entries(paired).len(), as_map_entries(flat).len());
    }

    #[test]
    fn reads_resp3_map_replies() {
        let value = redis::Value::Map(vec![(
            redis::Value::BulkString(b"field".to_vec()),
            redis::Value::BulkString(b"value".to_vec()),
        )]);
        let entries = pairs_to_entries(as_map_entries(value));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].field.text.as_deref(), Some("field"));
        assert_eq!(entries[0].value.text.as_deref(), Some("value"));
    }

    /// 非 UTF-8 的成员不能在解析这一步丢掉 —— 它们正是 codec 要处理的对象。
    #[test]
    fn keeps_non_utf8_members_as_bytes() {
        let items = [redis::Value::BulkString(vec![0x1f, 0x8b, 0x08])];
        let text = member_text(items.first());
        assert_eq!(text.text, None);
        assert!(text.base64.is_some());
    }

    #[test]
    fn rejects_invalid_base64_arguments() {
        assert!(decode_arg("not base64!!").is_err());
    }

    #[test]
    fn decodes_base64_arguments_to_raw_bytes() {
        assert_eq!(
            decode_arg("H4sI").expect("should decode"),
            vec![0x1f, 0x8b, 0x08]
        );
    }

    /// 重取要真的能拿回分页截掉的那一段，否则这条路径没有意义。
    ///
    /// `total_bytes` 的契约同时也在这里：重取成功 → `None` → 界面允许保存。
    #[test]
    fn the_refetch_limit_covers_what_the_page_limit_truncates() {
        let value = vec![b'x'; MEMBER_VALUE_LIMIT + 1];
        assert_eq!(
            text_from_bytes_limited(&value, MEMBER_VALUE_LIMIT).total_bytes,
            Some(value.len() as u64)
        );
        assert_eq!(
            text_from_bytes_limited(&value, FULL_VALUE_LIMIT).total_bytes,
            None
        );
    }

    #[test]
    fn pending_query_deserializes_with_optional_filters_absent() {
        let query: StreamPendingQuery =
            serde_json::from_str(r#"{"start":"-","end":"+","count":100}"#).unwrap();
        assert_eq!((query.consumer_base64, query.min_idle_ms), (None, None));
        let query: StreamPendingQuery = serde_json::from_str(
            r#"{"start":"(1-1","end":"+","count":5,"consumerBase64":"/w==","minIdleMs":1000}"#,
        )
        .unwrap();
        assert_eq!(query.consumer_base64.as_deref(), Some("/w=="));
        assert_eq!(query.min_idle_ms, Some(1000));
    }
}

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

use base64::{engine::general_purpose, Engine as _};
use serde::{Deserialize, Serialize};

pub use super::clone_task::{get_clone_task, start_clone_task};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{RedisText, TtlCondition, TtlMode};
use crate::services::capabilities::{self, Capability, CapabilityId, CapabilityState};
use crate::services::connection::{session_runtime, writable_runtime};
use crate::services::executor::{command_name, PipelineTarget, RedisExecutor};
use crate::services::redis_values::{
    decode_key, optional_bytes, text_from_bytes, text_from_bytes_limited, text_from_window,
    DEFAULT_VALUE_LIMIT,
};
use crate::state::AppState;

pub use super::key_write::{
    clone_key, create_key, key_exists, CreateKeyValue, KeyExpiry, KeyWriteResult,
};
use super::key_write::{MAX_INITIAL_BYTES, MAX_ROWS};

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

/* ── STRING ───────────────────────────────────────────── */

/// STRING 的窗口取值 pipeline：`STRLEN` + `GETRANGE start (start+length-1)`，
/// 一次往返同时拿到真实总长和这一段窗口。文本模式从 0 起（截断窗口），
/// 位图模式从任意字节起（`get_string_range`）。
///
/// 不用 `GET`：服务端会把**整个值**复制进这条连接的输出缓冲区再全量搬回来，
/// 只为在本地截出一个窗口 —— 512 MiB 的 key 对 256 KiB 的窗口是两千倍放大，
/// 服务端内存瞬时多出一个值的大小，传输本身还会顶穿 `REDIS_RESPONSE_TIMEOUT`
/// （百兆链路上 512 MiB 要 40 秒以上）。取值路径截的就是原始字节，
/// `GETRANGE` 与「GET 后在本地截」逐字节等价。
///
/// 单独抽出来是为了能单测：`GETRANGE` 的区间是**闭区间**，末下标写成
/// `start + length` 只会安静地多搬一个字节，而单元测试能看见。
/// `length` 由调用方保证非零。
fn string_window_probe(key: &[u8], start: u64, length: u64) -> redis::Pipeline {
    let mut probe = redis::pipe();
    probe.cmd("STRLEN").arg(key);
    probe
        .cmd("GETRANGE")
        .arg(key)
        .arg(start)
        .arg(start + length - 1);
    probe
}

/// 发窗口 pipeline 并组装 `RedisText`。`get_string_value` 与
/// `get_full_value` 的 string 分支共用，只差 `limit`。
async fn windowed_string_value(
    executor: &mut RedisExecutor,
    key: &[u8],
    limit: usize,
) -> AppResult<RedisText> {
    let reply = executor
        .query_pipeline_raw(
            string_window_probe(key, 0, limit as u64),
            PipelineTarget::Key(key),
        )
        .await?;
    // GETRANGE 那一格是值本身，它的错误（WRONGTYPE、ACL）要如实抛出，
    // 不能借着 `ignore_errors` 吞成空值 —— 对应旧写法里 GET 直接报错。
    // STRLEN 那一格坏了则降级：值还在，只是总长未知，读作 0 交给
    // `text_from_window` 的「窗口取满即截断」兜底。
    if let Some(redis::Value::ServerError(error)) = reply.get(1) {
        return Err(AppError::from_server_error("GETRANGE", error));
    }
    let reported_len =
        crate::services::redis_values::optional_value::<u64>(reply.first()).unwrap_or(0);
    let bytes = optional_bytes(reply.get(1)).unwrap_or_default();
    Ok(text_from_window(&bytes, reported_len, limit))
}

pub async fn get_string_value(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
) -> AppResult<RedisText> {
    let key = key.as_ref();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    windowed_string_value(&mut executor, key, DEFAULT_VALUE_LIMIT).await
}

/// `KEEPTTL` 不可用时的保存：`PTTL` → `SET` → 有 TTL 则 `PEXPIRE`。
///
/// 必须是脚本：分两条发会在 `SET` 与 `PEXPIRE` 之间留下一个永久 key 的窗口，
/// 同 `DELETE_LIST_ITEM_SCRIPT` 不拆成 `LSET` + `LREM` 的理由。
const SET_KEEP_TTL_SCRIPT: &str = r#"
local ttl = redis.call('PTTL', KEYS[1])
redis.call('SET', KEYS[1], ARGV[1])
if ttl > 0 then redis.call('PEXPIRE', KEYS[1], ttl) end
return 'OK'
"#;

/// 保存只更新值，原样保留原有过期时间 —— 裸 `SET` 会清掉 TTL。
///
/// 三条路径按能力 `setKeepTtl` 走，见 doc/backend/capabilities.md「STRING 保存」：
/// 支持与未知都发 `SET … KEEPTTL`（未知时被拒就降级）；不支持走脚本；
/// 脚本也不可用就拒绝保存。**绝不退回裸 `SET`。**
pub async fn set_string_value(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    value_base64: &str,
) -> AppResult<()> {
    let key = key.as_ref();
    let bytes = decode_arg(value_base64)?;
    let runtime = writable_runtime(state, connection_id, "SET").await?;
    let keep_ttl = runtime.capability(CapabilityId::SetKeepTtl);
    let mut executor = runtime.executor.lock().await;

    if keep_ttl.state == CapabilityState::Unsupported {
        let scripting = runtime.capability(CapabilityId::Scripting);
        if !scripting.usable {
            return Err(keep_ttl_refusal(
                ErrorCode::StringKeepTtlUnavailable,
                scripting,
            ));
        }
        let mut command = redis::cmd("EVAL");
        command.arg(SET_KEEP_TTL_SCRIPT).arg(1).arg(key).arg(bytes);
        let result = executor.query_raw(command).await;
        capabilities::guard(
            state,
            connection_id,
            &runtime,
            CapabilityId::Scripting,
            result,
        )?;
        return Ok(());
    }

    let mut command = redis::cmd("SET");
    command.arg(key).arg(bytes).arg("KEEPTTL");
    let result = executor.query_raw(command).await;
    capabilities::guard(
        state,
        connection_id,
        &runtime,
        CapabilityId::SetKeepTtl,
        result,
    )?;
    Ok(())
}

/* ── HYPERLOGLOG（string 的子形态）───────────────────── */

/// `redis_inspect_hll` 一次取回的窗口上限。dense 恒为 12,304 B；sparse 超过
/// `hll-sparse-max-bytes` 就会转 dense，正常值远小于这个数 —— 超出窗口的
/// "HLL"不是正常 HLL，`hll::inspect` 会据此降级而不是把整个大值搬过 IPC。
const HLL_INSPECT_FETCH_LIMIT: usize = 64 * 1024;

/// PFCOUNT。技术上它会回写头部的 8 字节基数缓存（物理字节变、逻辑值不变），
/// ACL 归类是 `@read`，所以走读路径、只读会话照常可用。
/// 对非 HLL 值服务端会报 WRONGTYPE —— 原样透传，前端靠它进入回退态。
pub async fn get_hll_count(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
) -> AppResult<u64> {
    let key = key.as_ref();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    count_of(&mut executor, "PFCOUNT", key).await
}

/// PFADD。元素是任意字节所以走 base64；返回"基数是否发生了变化"。
pub async fn add_hll_elements(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    elements_base64: &[String],
) -> AppResult<bool> {
    let key = key.as_ref();
    if elements_base64.is_empty() {
        return Err(AppError::InvalidCommand(
            "PFADD requires at least one element".into(),
        ));
    }
    let elements = decode_args(elements_base64)?;
    let runtime = writable_runtime(state, connection_id, "PFADD").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("PFADD");
    command.arg(key);
    for element in &elements {
        command.arg(element.as_slice());
    }
    let value = executor.query_raw(command).await?;
    Ok(crate::services::redis_values::optional_value::<i64>(Some(&value)).unwrap_or(0) == 1)
}

/// 结构查看器的数据：头部字段 + 展开成 16,384 个值的寄存器数组。
/// 解析全部在 Rust 做（6-bit 解包与 sparse 操作码是协议知识），
/// 前端只负责把数组画成热力图。原始字节视图走现有的 `get_string_value`。
pub async fn inspect_hll(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
) -> AppResult<crate::services::hll::HllInspect> {
    let key = key.as_ref();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    let reply = executor
        .query_pipeline_raw(
            string_window_probe(key, 0, HLL_INSPECT_FETCH_LIMIT as u64),
            PipelineTarget::Key(key),
        )
        .await?;
    let actual_bytes =
        crate::services::redis_values::optional_value::<u64>(reply.first()).unwrap_or(0);
    let bytes = optional_bytes(reply.get(1)).unwrap_or_default();
    Ok(crate::services::hll::inspect(&bytes, actual_bytes))
}

/* ── BITMAP（string 的位图查看模式）─────────────────── */

/// `redis_get_string_range` 一次最多取的字节数。前端一个窗口是 4 KiB，
/// 这个上限只防直接调用把一个大值整块搬过 IPC。
pub const STRING_RANGE_MAX_LENGTH: u64 = 64 * 1024;

/// `SETBIT` 的 offset 上限：2³² − 1（字符串最长 512 MiB）。服务端也会拒，
/// 但那时连接已经借出去了；前端也校验，见 doc/frontend/bitmap-mode.md「扩展」。
pub const SETBIT_MAX_OFFSET: u64 = u32::MAX as u64;

/// `BITPOS` / `BITCOUNT` 分块的字节数。两条命令在服务端都是 O(N)，
/// 一块 1 MiB 把单条命令的阻塞时间压在毫秒级。
pub const BITMAP_CHUNK_BYTES: u64 = 1024 * 1024;

/// 一次 `redis_bitpos` 最多扫多少字节。设上限是为了一次点击的耗时有界，
/// 不必为「找下一个 1」开任务；没找到就由前端从断点接着找。
pub const BITPOS_SCAN_LIMIT: u64 = 16 * 1024 * 1024;

/// 位图模式的一个窗口。
///
/// `strlen` 是值的总长，`data` 是 `[offset, offset+length)` 里真实存在的字节。
/// **这不是截断**：窗口是有意的局部，`data` 本身完整、不带 `totalBytes`——
/// 挪用 `totalBytes` 会让读到它的代码以为「这个值被截断了，只读」。
/// 见 doc/backend/ipc-contract.md「位图」。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StringRange {
    pub strlen: u64,
    pub data: RedisText,
}

/// `redis_bitpos` 的结果。命中时 `position` 是 bit offset；
/// 没命中时 `scanned_to_byte` 是这次扫到的下一个字节（不含），从它接着找即可。
/// `strlen` 让前端判断「已经到末尾」还是「上限内没有、还能继续」。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BitposResult {
    pub position: Option<u64>,
    pub scanned_to_byte: u64,
    pub strlen: u64,
}

/// `[start, stop)` 按 `chunk` 切成闭区间 `(s, e)`，`BITPOS` / `BITCOUNT` 的字节范围
/// 都是闭区间。`stop <= start` 时为空。
pub fn byte_chunks(start: u64, stop: u64, chunk: u64) -> Vec<(u64, u64)> {
    let mut ranges = Vec::new();
    let mut from = start;
    while from < stop {
        let to = stop.min(from.saturating_add(chunk));
        ranges.push((from, to - 1));
        from = to;
    }
    ranges
}

/// 一次 `redis_bitpos` 要发的范围：从 `start_byte` 起，到值的末尾或扫描上限为止。
fn bitpos_ranges(start_byte: u64, strlen: u64) -> Vec<(u64, u64)> {
    let stop = strlen.min(start_byte.saturating_add(BITPOS_SCAN_LIMIT));
    byte_chunks(start_byte, stop, BITMAP_CHUNK_BYTES)
}

fn check_setbit_offset(offset: u64) -> AppResult<()> {
    if offset > SETBIT_MAX_OFFSET {
        return Err(AppError::InvalidCommand(format!(
            "SETBIT offset must be at most {SETBIT_MAX_OFFSET}, got {offset}"
        )));
    }
    Ok(())
}

fn check_bit(bit: u8) -> AppResult<()> {
    if bit > 1 {
        return Err(AppError::InvalidCommand(format!(
            "bit must be 0 or 1, got {bit}"
        )));
    }
    Ok(())
}

/// 位图模式的窗口：`STRLEN` + `GETRANGE offset (offset+length-1)` 一个 pipeline。
///
/// 两格的错误都如实抛出：`GETRANGE` 那格是值本身（同 `windowed_string_value`）；
/// `STRLEN` 那格决定窗口条有几格，读作 0 会让界面说「值是空的」。
/// key 不存在时两格分别是 0 与空串，视图据此显示空状态。
pub async fn get_string_range(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    offset: u64,
    length: u64,
) -> AppResult<StringRange> {
    let key = key.as_ref();
    if length == 0 || length > STRING_RANGE_MAX_LENGTH {
        return Err(AppError::InvalidCommand(format!(
            "length must be between 1 and {STRING_RANGE_MAX_LENGTH}, got {length}"
        )));
    }
    if offset.checked_add(length).is_none() {
        return Err(AppError::InvalidCommand(format!(
            "offset {offset} is out of range"
        )));
    }
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    let reply = executor
        .query_pipeline_raw(
            string_window_probe(key, offset, length),
            PipelineTarget::Key(key),
        )
        .await?;
    if let Some(redis::Value::ServerError(error)) = reply.first() {
        return Err(AppError::from_server_error("STRLEN", error));
    }
    if let Some(redis::Value::ServerError(error)) = reply.get(1) {
        return Err(AppError::from_server_error("GETRANGE", error));
    }
    let strlen = crate::services::redis_values::optional_value::<u64>(reply.first()).unwrap_or(0);
    let bytes = optional_bytes(reply.get(1)).unwrap_or_default();
    Ok(StringRange {
        strlen,
        data: text_from_bytes(&bytes),
    })
}

/// `SETBIT`，返回这一位的原值。
///
/// 不动 TTL，所以没有 `set_string_value` 那套 `KEEPTTL` 保护。offset 落在值之外时服务端会补零
/// 扩展——这一步要不要发由前端判断（见 doc/frontend/bitmap-mode.md「扩展」），后端只拦上限。
pub async fn set_bit(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    offset: u64,
    value: u8,
) -> AppResult<u8> {
    let key = key.as_ref();
    check_setbit_offset(offset)?;
    check_bit(value)?;
    let runtime = writable_runtime(state, connection_id, "SETBIT").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("SETBIT");
    command.arg(key).arg(offset).arg(value);
    let reply = executor.query_raw(command).await?;
    Ok(crate::services::redis_values::optional_value::<u8>(Some(&reply)).unwrap_or(0))
}

/// 从 `start_byte` 起找下一个值为 `bit` 的位：1 MiB 一块发 `BITPOS key bit s e`，
/// 最多扫 `BITPOS_SCAN_LIMIT`。
///
/// **`end` 每块都显式给**：不给 `end` 找 0 时，全 1 的值返回的是「末尾之后」那个越界位置，
/// 而不是 -1。分块让单条命令的阻塞有界——`BITPOS` 在长串 0 / 1 上是 O(N) 的。
/// 每块单独借一次连接，块与块之间交互命令可以插队。
pub async fn bitpos(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    bit: u8,
    start_byte: u64,
) -> AppResult<BitposResult> {
    let key = key.as_ref();
    check_bit(bit)?;
    let runtime = session_runtime(state, connection_id).await?;
    let strlen = {
        let mut executor = runtime.executor.lock().await;
        count_of(&mut executor, "STRLEN", key).await?
    };
    let ranges = bitpos_ranges(start_byte, strlen);
    let mut scanned_to_byte = start_byte.min(strlen);
    for (start, end) in ranges {
        let mut command = redis::cmd("BITPOS");
        command.arg(key).arg(bit).arg(start).arg(end);
        let reply = {
            let mut executor = runtime.executor.lock().await;
            executor.query_raw(command).await?
        };
        let position =
            crate::services::redis_values::optional_value::<i64>(Some(&reply)).unwrap_or(-1);
        if position >= 0 {
            return Ok(BitposResult {
                position: Some(position as u64),
                scanned_to_byte: end + 1,
                strlen,
            });
        }
        scanned_to_byte = end + 1;
    }
    Ok(BitposResult {
        position: None,
        scanned_to_byte,
        strlen,
    })
}

/// 小值的全量计数：`STRLEN` + `BITCOUNT key 0 (1 MiB-1)` 一个 pipeline。
///
/// 只接受不超过 `BITMAP_CHUNK_BYTES` 的值，更大的走任务 `bitcount`（`start_bitcount_task`）。
/// `BITCOUNT` 带着范围发，服务端的工作量因此恒有上界——先 `STRLEN` 再决定发不发，
/// 中间值被别人写大了，一条不带范围的 `BITCOUNT` 就会扫过整个大值。
pub async fn bitcount(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
) -> AppResult<u64> {
    let key = key.as_ref();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    let mut probe = redis::pipe();
    probe.cmd("STRLEN").arg(key);
    probe
        .cmd("BITCOUNT")
        .arg(key)
        .arg(0)
        .arg(BITMAP_CHUNK_BYTES - 1);
    let reply = executor
        .query_pipeline_raw(probe, PipelineTarget::Key(key))
        .await?;
    if let Some(redis::Value::ServerError(error)) = reply.first() {
        return Err(AppError::from_server_error("STRLEN", error));
    }
    if let Some(redis::Value::ServerError(error)) = reply.get(1) {
        return Err(AppError::from_server_error("BITCOUNT", error));
    }
    let strlen = crate::services::redis_values::optional_value::<u64>(reply.first()).unwrap_or(0);
    if strlen > BITMAP_CHUNK_BYTES {
        return Err(AppError::InvalidCommand(format!(
            "value is {strlen} bytes; values over {BITMAP_CHUNK_BYTES} bytes are counted by the bitcount task"
        )));
    }
    Ok(crate::services::redis_values::optional_value::<u64>(reply.get(1)).unwrap_or(0))
}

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

/* ── SET ──────────────────────────────────────────────── */

pub async fn get_set_members(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    cursor: &str,
    pattern: Option<String>,
    count: Option<usize>,
) -> AppResult<MemberPage> {
    let key = key.as_ref();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut command = redis::cmd("SSCAN");
    command.arg(key).arg(cursor);
    if let Some(pattern) = pattern.filter(|value| !value.is_empty()) {
        command.arg("MATCH").arg(pattern);
    }
    command.arg("COUNT").arg(count.unwrap_or(200));

    let (next_cursor, items) = parse_scan_reply(executor.query_raw(command).await?)?;
    Ok(MemberPage {
        members: items.iter().map(|item| member_text(Some(item))).collect(),
        completed: next_cursor == "0",
        cursor: next_cursor,
    })
}

pub async fn add_set_members(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    members_base64: &[String],
) -> AppResult<u64> {
    let key = key.as_ref();
    let members = decode_args(members_base64)?;
    if members.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "SADD").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("SADD");
    command.arg(key);
    for member in members {
        command.arg(member);
    }
    let value = executor.query_raw(command).await?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

pub async fn delete_set_members(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    members_base64: &[String],
) -> AppResult<u64> {
    let key = key.as_ref();
    let members = decode_args(members_base64)?;
    if members.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "SREM").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("SREM");
    command.arg(key);
    for member in members {
        command.arg(member);
    }
    let value = executor.query_raw(command).await?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

/* ── LIST ─────────────────────────────────────────────── */

pub async fn get_list_range(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    start: i64,
    stop: i64,
) -> AppResult<ListPage> {
    let key = key.as_ref();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let total = count_of(&mut executor, "LLEN", key).await?;
    let mut command = redis::cmd("LRANGE");
    command.arg(key).arg(start).arg(stop);
    let value = executor.query_raw(command).await?;
    let items = match value {
        redis::Value::Array(items) => items,
        redis::Value::Nil => Vec::new(),
        other => vec![other],
    };

    Ok(ListPage {
        items: items.iter().map(|item| member_text(Some(item))).collect(),
        start,
        total,
    })
}

pub async fn set_list_item(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    index: i64,
    value_base64: &str,
) -> AppResult<()> {
    let key = key.as_ref();
    let bytes = decode_arg(value_base64)?;
    let runtime = writable_runtime(state, connection_id, "LSET").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("LSET");
    command.arg(key).arg(index).arg(bytes);
    executor.query_raw(command).await?;
    Ok(())
}

pub async fn push_list_item(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    value_base64: &str,
    tail: bool,
) -> AppResult<u64> {
    let key = key.as_ref();
    let bytes = decode_arg(value_base64)?;
    let intent = if tail { "RPUSH" } else { "LPUSH" };
    let runtime = writable_runtime(state, connection_id, intent).await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd(intent);
    command.arg(key).arg(bytes);
    let value = executor.query_raw(command).await?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

/// 按下标删除一个 List 元素。
///
/// Redis 没有这个命令，惯用做法是 `LSET` 成哨兵再 `LREM` 掉。前端 v0.1 就是
/// 这么做的（`ListViewer.vue`），但那是**两条独立命令**：中间任何一次并发写
/// 都会让 LREM 删到别的元素上，而且用户永远不会知道。
///
/// 包成 Lua 就是原子的。哨兵用每次调用现生成的 UUID —— 脚本本身已经原子，
/// 这一步是为了防止列表里恰好存在一个与哨兵相同的元素被 LREM 抢先删掉。
const DELETE_LIST_ITEM_SCRIPT: &str = r#"
local current = redis.call('LINDEX', KEYS[1], ARGV[1])
if current == false then return 0 end
redis.call('LSET', KEYS[1], ARGV[1], ARGV[2])
redis.call('LREM', KEYS[1], 1, ARGV[2])
return 1
"#;

pub async fn delete_list_item(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    index: i64,
) -> AppResult<bool> {
    let key = key.as_ref();
    let runtime = writable_runtime(state, connection_id, "LREM").await?;
    capabilities::require(&runtime, CapabilityId::Scripting)?;
    let mut executor = runtime.executor.lock().await;
    let sentinel = format!("__tsubasa_del_{}", uuid::Uuid::new_v4());

    let mut command = redis::cmd("EVAL");
    command
        .arg(DELETE_LIST_ITEM_SCRIPT)
        .arg(1)
        .arg(key)
        .arg(index)
        .arg(sentinel);
    let result = executor.query_raw(command).await;
    let value = capabilities::guard(
        state,
        connection_id,
        &runtime,
        CapabilityId::Scripting,
        result,
    )?;
    Ok(crate::services::redis_values::optional_value::<i64>(Some(&value)).unwrap_or(0) == 1)
}

/* ── ZSET ─────────────────────────────────────────────── */

pub async fn get_zset_range(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    start: i64,
    stop: i64,
    rev: bool,
) -> AppResult<ZSetPage> {
    let key = key.as_ref();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let total = count_of(&mut executor, "ZCARD", key).await?;
    let mut command = redis::cmd(if rev { "ZREVRANGE" } else { "ZRANGE" });
    command.arg(key).arg(start).arg(stop).arg("WITHSCORES");
    let value = executor.query_raw(command).await?;

    // RESP2 是 [m, s, m, s…]，RESP3 可能是 [[m, s], …] —— 差异在这里吃掉，
    // 不再让前端用 Array.isArray(reply[0]) 去嗅探。
    let items = as_map_entries(value);
    let mut members = Vec::with_capacity(items.len() / 2);
    let mut index = 0;
    while index + 1 < items.len() {
        members.push(ZSetMember {
            member: member_text(items.get(index)),
            score: plain_string(items.get(index + 1)),
        });
        index += 2;
    }

    Ok(ZSetPage {
        members,
        start,
        total,
    })
}

pub async fn add_zset_member(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    member_base64: &str,
    score: &str,
) -> AppResult<()> {
    let key = key.as_ref();
    let member = decode_arg(member_base64)?;
    let runtime = writable_runtime(state, connection_id, "ZADD").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("ZADD");
    command.arg(key).arg(score).arg(member);
    executor.query_raw(command).await?;
    Ok(())
}

pub async fn delete_zset_members(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    members_base64: &[String],
) -> AppResult<u64> {
    let key = key.as_ref();
    let members = decode_args(members_base64)?;
    if members.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "ZREM").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("ZREM");
    command.arg(key);
    for member in members {
        command.arg(member);
    }
    let value = executor.query_raw(command).await?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

/* ── STREAM ───────────────────────────────────────────── */

/// 把 `(ms-seq` 开区间端点换成相邻的闭区间 ID；`None` 表示区间必然为空。
///
/// `(` 开区间语法是 Redis 6.2 才有的，5.x / 6.0 一律回 `Invalid stream ID`，
/// 续页（前端从上一批的边界 ID 开排他）第二页起就失败。Stream ID 是两段 u64，
/// 相邻 ID 算得出来，所以这里不按版本分支，所有服务端走同一条路径。
///
/// `is_start` 是逻辑下界（与 `rev` 无关）：下界取后继，上界取前驱。
/// 解析不了的形态（`-` / `+`、不完整 ID）原样交给服务端裁决。
fn close_exclusive_bound(bound: &str, is_start: bool) -> Option<String> {
    let Some(id) = bound.strip_prefix('(') else {
        return Some(bound.to_string());
    };
    let Some((ms, seq)) = parse_stream_id(id) else {
        return Some(bound.to_string());
    };
    let adjacent = if is_start {
        match seq.checked_add(1) {
            Some(seq) => Some((ms, seq)),
            None => ms.checked_add(1).map(|ms| (ms, 0)),
        }
    } else {
        match seq.checked_sub(1) {
            Some(seq) => Some((ms, seq)),
            None => ms.checked_sub(1).map(|ms| (ms, u64::MAX)),
        }
    };
    adjacent.map(|(ms, seq)| format!("{ms}-{seq}"))
}

pub async fn get_stream_entries(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    start: &str,
    end: &str,
    count: Option<usize>,
    rev: bool,
) -> AppResult<StreamPage> {
    let key = key.as_ref();
    let start = close_exclusive_bound(start, true);
    let end = close_exclusive_bound(end, false);

    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let total = count_of(&mut executor, "XLEN", key).await?;
    let (Some(start), Some(end)) = (start, end) else {
        return Ok(StreamPage {
            entries: Vec::new(),
            total,
        });
    };
    // XREVRANGE 的区间端点是反着写的：先 end 再 start。
    let mut command = redis::cmd(if rev { "XREVRANGE" } else { "XRANGE" });
    command.arg(key);
    if rev {
        command.arg(end).arg(start);
    } else {
        command.arg(start).arg(end);
    }
    if let Some(count) = count {
        command.arg("COUNT").arg(count);
    }

    let value = executor.query_raw(command).await?;
    let rows = match value {
        redis::Value::Array(items) => items,
        _ => Vec::new(),
    };

    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let redis::Value::Array(mut parts) = row else {
            continue;
        };
        if parts.is_empty() {
            continue;
        }
        let id = plain_string(Some(&parts.remove(0)));
        let fields = parts
            .into_iter()
            .next()
            .map(|value| pairs_to_entries(as_map_entries(value)))
            .unwrap_or_default();
        entries.push(StreamEntry { id, fields });
    }

    Ok(StreamPage { entries, total })
}

/* ── STREAM 消费组（只读） ────────────────────────────── */

/// 一次 `redis_get_stream_pending` 最多取的 PEL 条数。PEL 可能有几十万条，界面按 ID 区间续页。
const MAX_STREAM_PENDING_COUNT: usize = 1_000;
/// 按闲置筛选时每条 `XPENDING` 读多少行。
const PENDING_SCAN_BATCH: usize = 1_000;
/// 按闲置筛选时一次调用最多扫多少行 PEL。满足条件的稀疏时，凑满一页可能要扫完整个 PEL；
/// 设上限是为了一次「加载更多」的耗时有界（同 `BITPOS_SCAN_LIMIT`、`MAX_AUTOCLAIM_ROUNDS`），
/// 没扫完由前端从 `next` 接着读。
const MAX_PENDING_SCAN: usize = 10_000;

/// `XINFO` 的一行是一串 field/value 对（RESP3 下是 map），字段顺序不保证，所以按名字取。
/// 认不出的字段跳过：新版本会加字段（7.0 的 `entries-read`、7.2 的 `inactive`）。
///
/// RESP2 的扁平数组按位置两两配对，**不经** `flatten_pairs`：那会把任何一个恰好是 2 元素数组的
/// 值拆成两格，让后面的字段全部错位 —— 将来哪个版本加一个数组值的字段，组名就读成了别的东西。
fn info_fields(row: redis::Value) -> Vec<(String, redis::Value)> {
    let items = match row {
        redis::Value::Map(entries) => {
            return entries
                .into_iter()
                .map(|(name, value)| (plain_string(Some(&name)), value))
                .collect()
        }
        redis::Value::Array(items) => items,
        _ => return Vec::new(),
    };
    let mut items = items.into_iter();
    let mut fields = Vec::new();
    while let (Some(name), Some(value)) = (items.next(), items.next()) {
        fields.push((plain_string(Some(&name)), value));
    }
    fields
}

fn rows_of(value: redis::Value) -> Vec<redis::Value> {
    match value {
        redis::Value::Array(items) => items,
        _ => Vec::new(),
    }
}

fn parse_xinfo_groups(value: redis::Value) -> Vec<StreamGroup> {
    rows_of(value)
        .into_iter()
        .map(|row| {
            let mut group = StreamGroup {
                name: RedisText::default(),
                consumers: 0,
                pending: 0,
                last_delivered_id: String::new(),
                entries_read: None,
                lag: None,
            };
            for (name, value) in info_fields(row) {
                let value = Some(&value);
                match name.as_str() {
                    "name" => group.name = short_text(value),
                    "consumers" => {
                        group.consumers =
                            crate::services::redis_values::optional_value::<u64>(value).unwrap_or(0)
                    }
                    "pending" => {
                        group.pending =
                            crate::services::redis_values::optional_value::<u64>(value).unwrap_or(0)
                    }
                    "last-delivered-id" => group.last_delivered_id = plain_string(value),
                    "entries-read" => {
                        group.entries_read =
                            crate::services::redis_values::optional_value::<u64>(value)
                    }
                    "lag" => {
                        group.lag = crate::services::redis_values::optional_value::<u64>(value)
                    }
                    _ => {}
                }
            }
            group
        })
        .collect()
}

fn parse_xinfo_consumers(value: redis::Value) -> Vec<StreamConsumer> {
    rows_of(value)
        .into_iter()
        .map(|row| {
            let mut consumer = StreamConsumer {
                name: RedisText::default(),
                pending: 0,
                idle_ms: 0,
                inactive_ms: None,
            };
            for (name, value) in info_fields(row) {
                let value = Some(&value);
                match name.as_str() {
                    "name" => consumer.name = short_text(value),
                    "pending" => {
                        consumer.pending =
                            crate::services::redis_values::optional_value::<u64>(value).unwrap_or(0)
                    }
                    "idle" => {
                        consumer.idle_ms =
                            crate::services::redis_values::optional_value::<i64>(value).unwrap_or(0)
                    }
                    "inactive" => {
                        consumer.inactive_ms =
                            crate::services::redis_values::optional_value::<i64>(value)
                    }
                    _ => {}
                }
            }
            consumer
        })
        .collect()
}

fn malformed_xpending(what: &str) -> AppError {
    AppError::RedisCommandFailed(format!("XPENDING reply is malformed: {what}"))
}

/// 汇总形式 `[count, min-id, max-id, [[consumer, count]…]]`。PEL 为空时后三格是 nil。
/// 每个消费者的条数在 RESP2 下是 bulk string，`optional_value` 一并吃掉。
fn parse_xpending_summary(value: redis::Value) -> AppResult<StreamPendingSummary> {
    let redis::Value::Array(parts) = value else {
        return Err(malformed_xpending("summary is not an array"));
    };
    if parts.len() != 4 {
        return Err(malformed_xpending("summary does not have four parts"));
    }
    let mut consumers = Vec::new();
    for row in rows_of(parts[3].clone()) {
        let pair = as_map_entries(row);
        if pair.len() != 2 {
            return Err(malformed_xpending(
                "a consumer row is not a name/count pair",
            ));
        }
        consumers.push(StreamPendingConsumer {
            name: short_text(pair.first()),
            count: crate::services::redis_values::optional_value::<u64>(pair.get(1)).unwrap_or(0),
        });
    }
    Ok(StreamPendingSummary {
        count: crate::services::redis_values::optional_value::<u64>(parts.first()).unwrap_or(0),
        min_id: optional_bytes(parts.get(1)).map(|bytes| String::from_utf8_lossy(&bytes).into()),
        max_id: optional_bytes(parts.get(2)).map(|bytes| String::from_utf8_lossy(&bytes).into()),
        consumers,
    })
}

/// 扩展形式，每行 `[id, consumer, idle-ms, deliveries]`。
///
/// 形状不对就报错而不是跳过：续页从最后一行的 ID 开排他，悄悄少一行会让界面以为读全了。
fn parse_xpending_entries(value: redis::Value) -> AppResult<Vec<StreamPendingEntry>> {
    let rows = match value {
        redis::Value::Array(rows) => rows,
        redis::Value::Nil => Vec::new(),
        _ => return Err(malformed_xpending("the entry list is not an array")),
    };
    rows.into_iter()
        .map(|row| {
            let redis::Value::Array(cells) = row else {
                return Err(malformed_xpending("an entry is not an array"));
            };
            if cells.len() != 4 {
                return Err(malformed_xpending("an entry does not have four cells"));
            }
            let id = optional_bytes(cells.first())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .ok_or_else(|| malformed_xpending("an entry has no ID"))?;
            Ok(StreamPendingEntry {
                id,
                consumer: short_text(cells.get(1)),
                idle_ms: crate::services::redis_values::optional_value::<i64>(cells.get(2))
                    .unwrap_or(0),
                deliveries: crate::services::redis_values::optional_value::<u64>(cells.get(3))
                    .unwrap_or(0),
            })
        })
        .collect()
}

fn check_pending_count(count: usize) -> AppResult<()> {
    if count == 0 || count > MAX_STREAM_PENDING_COUNT {
        return Err(AppError::coded(ErrorCode::StreamInvalidCount)
            .arg("what", "pending")
            .arg("max", MAX_STREAM_PENDING_COUNT)
            .arg("count", count)
            .into());
    }
    Ok(())
}

/// 拼 `XPENDING key group start end count [consumer]`；`None` 表示区间必然为空。
///
/// 不发 `IDLE`（见 `get_stream_pending`）。开区间与条目分页同一条路径（`close_exclusive_bound`）：
/// 5.x / 6.0 不认 `(`。
fn build_xpending(
    key: &[u8],
    group: &[u8],
    start: &str,
    end: &str,
    count: usize,
    consumer: Option<&[u8]>,
) -> Option<redis::Cmd> {
    let (Some(start), Some(end)) = (
        close_exclusive_bound(start, true),
        close_exclusive_bound(end, false),
    ) else {
        return None;
    };
    let mut command = redis::cmd("XPENDING");
    command.arg(key).arg(group).arg(start).arg(end).arg(count);
    if let Some(consumer) = consumer {
        command.arg(consumer);
    }
    Some(command)
}

/// 最小闲置筛选的判据，与服务端 `XPENDING … IDLE` 一致：被 `XNACK` 释放的条目（闲置回 -1）
/// 算作满足任何阈值 —— 服务端拿「现在 − 最后投递时间」比，而释放把最后投递时间置成了 0
/// （Redis 8.12 e2e 实测：`IDLE 999999999` 照样回它们）。这也与「任何认领都能立刻拿到它们」一致。
fn idle_at_least(entry: &StreamPendingEntry, min_idle_ms: u64) -> bool {
    entry.idle_ms < 0 || entry.idle_ms as u64 >= min_idle_ms
}

/// 读写消费组时认得出的两种「对象不在了」：组被别处删掉（`NOGROUP`），key 被删掉
/// （`XINFO` 回 `ERR no such key`，`XGROUP` 各子命令回 `ERR The XGROUP subcommand requires the key
/// to exist…`；`XPENDING` / `XCLAIM` 对不存在的 key 也回 `NOGROUP`）。再加建组撞上同名组
/// （`BUSYGROUP`）。界面据此回到未选中 / 提示 key 已不存在，而不是展示英文原话。
/// 英文原话在 Redis 5 / 6 / 7 / 8 与 Valkey 8 上一致（e2e 实测）。
fn translate_group_error(error: AppError) -> AppError {
    if let AppError::RedisCommandFailed(detail) = &error {
        if detail.contains("NOGROUP") {
            return stream_fault(ErrorCode::StreamNoGroup);
        }
        if detail.contains("BUSYGROUP") {
            return stream_fault(ErrorCode::StreamGroupExists);
        }
        if detail.to_ascii_lowercase().contains("no such key")
            || detail.contains("requires the key to exist")
        {
            return stream_fault(ErrorCode::StreamKeyMissing);
        }
    }
    error
}

pub async fn get_stream_groups(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
) -> AppResult<Vec<StreamGroup>> {
    let key = key.as_ref();
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut command = redis::cmd("XINFO");
    command.arg("GROUPS").arg(key);
    let value = executor
        .query_raw(command)
        .await
        .map_err(translate_group_error)?;
    Ok(parse_xinfo_groups(value))
}

/// `XINFO CONSUMERS`。只读会话也能读。
pub async fn get_stream_consumers(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
) -> AppResult<Vec<StreamConsumer>> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut command = redis::cmd("XINFO");
    command.arg("CONSUMERS").arg(key).arg(group);
    let value = executor
        .query_raw(command)
        .await
        .map_err(translate_group_error)?;
    Ok(parse_xinfo_consumers(value))
}

/// `XPENDING key group` 的汇总。
pub async fn get_stream_pending_summary(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
) -> AppResult<StreamPendingSummary> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut command = redis::cmd("XPENDING");
    command.arg(key).arg(group);
    let value = executor
        .query_raw(command)
        .await
        .map_err(translate_group_error)?;
    parse_xpending_summary(value)
}

/// PEL 明细，按 ID 升序、ID 区间分页。
///
/// 最小闲置在这里筛，不发 `XPENDING … IDLE`：带 `IDLE` 时不满足的条目不消耗 `COUNT`，
/// 满足条件的稀疏时单条命令会扫完整个区间，在几十万条的 PEL 上阻塞实例。这里逐批读
/// （每条至多 `PENDING_SCAN_BATCH` 行），直到凑满 `count` 条、本次扫描到 `MAX_PENDING_SCAN` 行、
/// 或区间扫完，返回 `next` 让前端接着读 —— 一次调用的服务端工作量有界。顺带在不认 `IDLE` 的
/// 5.x / 6.0 上照样能筛。每批单独借一次连接，批与批之间交互命令可以插队。
///
/// 不筛闲置时一条命令就够：每一行都算数，`COUNT` 本身就是上界。
pub async fn get_stream_pending(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    query: &StreamPendingQuery,
) -> AppResult<StreamPendingPage> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let consumer = query
        .consumer_base64
        .as_deref()
        .map(decode_arg)
        .transpose()?;
    check_pending_count(query.count)?;
    let min_idle = query.min_idle_ms.filter(|ms| *ms > 0);
    let runtime = session_runtime(state, connection_id).await?;

    let mut page = StreamPendingPage {
        entries: Vec::new(),
        next: None,
    };
    let mut start = query.start.clone();
    let mut scanned = 0;
    loop {
        let batch = match min_idle {
            None => query.count - page.entries.len(),
            Some(_) => PENDING_SCAN_BATCH.min(MAX_PENDING_SCAN - scanned),
        };
        let Some(command) =
            build_xpending(key, &group, &start, &query.end, batch, consumer.as_deref())
        else {
            return Ok(page);
        };
        let reply = {
            let mut executor = runtime.executor.lock().await;
            executor.query_raw(command).await
        };
        let rows = parse_xpending_entries(reply.map_err(translate_group_error)?)?;
        // 回得比要的少：区间扫完了
        let exhausted = rows.len() < batch;
        scanned += rows.len();
        let mut last = None;
        let mut rows = rows.into_iter().peekable();
        while let Some(entry) = rows.next() {
            let id = entry.id.clone();
            if min_idle.is_none_or(|min| idle_at_least(&entry, min)) {
                page.entries.push(entry);
            }
            if page.entries.len() == query.count {
                // 这一批后面还有没看的行、或区间没扫完：从这一行之后接着读
                if !exhausted || rows.peek().is_some() {
                    page.next = Some(id);
                }
                return Ok(page);
            }
            last = Some(id);
        }
        let Some(last) = last else {
            return Ok(page);
        };
        if exhausted {
            return Ok(page);
        }
        if scanned >= MAX_PENDING_SCAN {
            page.next = Some(last);
            return Ok(page);
        }
        start = format!("({last}");
    }
}

/* ── STREAM 写入 ──────────────────────────────────────── */

/// 带 ID 清单的写命令（`XDEL` / `XACK` / `XCLAIM` / `XNACK`）一次调用最多带的 ID 数。
/// 勾选只来自已加载的行，到这个量级已经是误操作，所以它们是命令而不是任务。
const MAX_STREAM_BATCH_IDS: usize = 10_000;
/// 每条命令带的 ID 数：单条命令的参数越多，服务端单次阻塞越久。
const STREAM_ID_CHUNK: usize = 1_000;

/// 认得出的 Stream 错误：句子在前端词典，服务端的英文原话不透出
/// （认不出的仍走 `RedisCommandFailed`）。
fn stream_fault(code: ErrorCode) -> AppError {
    AppError::coded(code).into()
}

/// `redis.stream_invalid_id`：`form` 决定句子说的是哪一种 ID。
fn invalid_stream_id(form: &str, id: &str) -> AppError {
    AppError::coded(ErrorCode::StreamInvalidId)
        .arg("form", form)
        .arg("id", id)
        .into()
}

/// 只认纯十进制数字：`u64::from_str` 还收 `+5`，那不是界面上会出现的 ID 形态。
fn parse_decimal(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// 完整的 `<ms>-<seq>`。
fn parse_stream_id(id: &str) -> Option<(u64, u64)> {
    let (ms, seq) = id.split_once('-')?;
    Some((parse_decimal(ms)?, parse_decimal(seq)?))
}

/// XADD 的一对字段。字段名与值都是任意字节，所以都走 base64。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamFieldInput {
    pub field_base64: String,
    pub value_base64: String,
}

/// 拼 `XADD`。字段允许重名（Redis 允许，新建 key 时也不去重）；行数与总字节的上限
/// 与新建 key 共用一份，追加一条消息和新建时写第一条是同一件事。
fn build_xadd(key: &[u8], id: &str, fields: &[StreamFieldInput]) -> AppResult<redis::Cmd> {
    if id != "*" && parse_stream_id(id).is_none() {
        return Err(invalid_stream_id("add", id));
    }
    if fields.is_empty() || fields.len() > MAX_ROWS {
        return Err(AppError::coded(ErrorCode::StreamInvalidFields)
            .arg("max", MAX_ROWS)
            .into());
    }
    let mut command = redis::cmd("XADD");
    command.arg(key).arg(id);
    let mut total = 0;
    for field in fields {
        for encoded in [&field.field_base64, &field.value_base64] {
            let bytes = decode_arg(encoded)?;
            total += bytes.len();
            if total > MAX_INITIAL_BYTES {
                return Err(AppError::coded(ErrorCode::StreamTooLarge)
                    .arg("limitMib", MAX_INITIAL_BYTES / 1024 / 1024)
                    .into());
            }
            command.arg(bytes);
        }
    }
    Ok(command)
}

/// 显式 ID 被拒的两条错误翻成人话，其余原样。
fn translate_xadd_error(error: AppError) -> AppError {
    if let AppError::RedisCommandFailed(detail) = &error {
        // 判据是 last-generated-id，被删掉的条目也推高过它 —— 用户手里只有表里看得到的 ID，
        // 不说清楚这一点，他会对着「明明比最大的那条大」的 ID 想不通
        if detail.contains("equal or smaller than the target stream top item") {
            return stream_fault(ErrorCode::StreamIdTooSmall);
        }
        if detail.contains("must be greater than 0-0") {
            return stream_fault(ErrorCode::StreamIdZero);
        }
    }
    error
}

/// XADD，返回新条目的 ID。
///
/// 不带 `NOMKSTREAM`：key 刚被别处删掉时会重新建出来，与 List 追加（`push_list_item`）一致。
pub async fn stream_add(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    id: &str,
    fields: &[StreamFieldInput],
) -> AppResult<String> {
    let key = key.as_ref();
    let command = build_xadd(key, id, fields)?;
    let runtime = writable_runtime(state, connection_id, "XADD").await?;
    let mut executor = runtime.executor.lock().await;
    let value = executor
        .query_raw(command)
        .await
        .map_err(translate_xadd_error)?;
    Ok(plain_string(Some(&value)))
}

/// 校验 ID 清单并按 `STREAM_ID_CHUNK` 切块。`operation` 进 `args`（`delete` / `ack` / `claim` /
/// `nack` / `ackDelete`），前端按它选整句。
/// 只收完整的 `<ms>-<seq>`：这些 ID 都来自表里的行，不完整说明拼错了，不让服务端去猜。
fn stream_id_chunks<'a>(
    ids: &'a [String],
    operation: &str,
) -> AppResult<std::slice::Chunks<'a, String>> {
    if ids.len() > MAX_STREAM_BATCH_IDS {
        return Err(AppError::coded(ErrorCode::StreamTooManyIds)
            .arg("operation", operation)
            .arg("max", MAX_STREAM_BATCH_IDS)
            .arg("count", ids.len())
            .into());
    }
    if let Some(bad) = ids.iter().find(|id| parse_stream_id(id).is_none()) {
        return Err(invalid_stream_id("entry", bad));
    }
    Ok(ids.chunks(STREAM_ID_CHUNK))
}

/// 去掉重复的 ID，保留第一次出现的顺序。只用在回复是条数或 ID 清单的命令上：
/// `XNACK` 对同一个 ID 写几次就释放几次（`silent` 每次都把投递次数再减一、计数也算几次），
/// `XCLAIM … JUSTID` 把它在回复里列几次（e2e 实测 8.12）；`XACK` / `XDEL` 重复无害，一并去掉，
/// 条数才与「勾了几条」可比。逐 ID 回结局的 `XACKDEL` / `XDELEX` 不去重：结局按下标对应 `ids`。
fn unique_ids(ids: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(ids.len());
    ids.iter()
        .filter(|id| seen.insert(id.as_str()))
        .cloned()
        .collect()
}

/// 校验并分块拼 `XDEL`。
fn build_xdel_chunks(key: &[u8], ids: &[String]) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "delete")?
        .map(|chunk| {
            let mut command = redis::cmd("XDEL");
            command.arg(key).arg(chunk);
            command
        })
        .collect())
}

/// 超时、断线：命令可能已经在服务端执行了，只是回复没回来。
fn outcome_unknown(error: &redis::RedisError) -> bool {
    error.is_io_error() || error.is_timeout() || error.is_connection_dropped()
}

/// 逐块发送同一个 key 上的分块命令，`absorb` 把每块的回复并进累计值 `done`。
/// 单 key，集群下每一块都落在同一个节点。
///
/// - 第一块就失败：什么都没确认，原样返回（经 `translate`）——权限、类型、组不存在这些分类
///   不能被「中途失败」吞掉。超时 / 断线时这一块仍可能已在服务端执行，所以前端失败后整体重读；
///   重复执行不是无害的命令（`XNACK`）再经 `unknown_first` 把这一点说出来。
/// - 之后的块失败：失败那一块同样可能已经执行，`partial` 只报已确认的部分。
///   回复形状不对也归这一种：命令已经执行了，只是说不清结果。
async fn send_stream_chunks<T>(
    executor: &mut RedisExecutor,
    commands: Vec<redis::Cmd>,
    mut done: T,
    absorb: impl Fn(&mut T, redis::Value) -> AppResult<()>,
    translate: fn(AppError) -> AppError,
    unknown_first: fn(AppError) -> AppError,
    partial: impl FnOnce(&T, AppError) -> AppError,
) -> AppResult<T> {
    for (sent, command) in commands.into_iter().enumerate() {
        let name = command_name(&command);
        let error = match executor.query_raw_detailed(command).await {
            Ok(value) => match absorb(&mut done, value) {
                Ok(()) => continue,
                Err(error) => error,
            },
            Err(error) if sent == 0 => {
                let unknown = outcome_unknown(&error);
                let error = translate(AppError::from_redis(&name, &error));
                return Err(if unknown { unknown_first(error) } else { error });
            }
            Err(error) => translate(AppError::from_redis(&name, &error)),
        };
        return Err(partial(&done, error));
    }
    Ok(done)
}

/// 整数回复（`XDEL` / `XACK` 的条数）累加。
fn add_count(total: &mut u64, value: redis::Value) -> AppResult<()> {
    *total += crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0);
    Ok(())
}

/// 已经有块成功之后的失败（`redis.stream_*_partial`）：`args` 只报已确认的部分，原错误进 `cause`。
fn partial_stream_fault(code: ErrorCode, done: &[(&str, u64)], error: AppError) -> AppError {
    let mut fault = AppError::coded(code).cause(&error);
    for (name, value) in done {
        fault = fault.arg(name, *value);
    }
    fault.into()
}

/// XDEL 重复执行无害，重新加载后再删即可。
fn partial_delete_fault(deleted: u64, error: AppError) -> AppError {
    partial_stream_fault(
        ErrorCode::StreamDeletePartial,
        &[("deleted", deleted)],
        error,
    )
}

/// XDEL，返回实际删除数（不存在的、被并发删掉的不计）。
pub async fn stream_delete(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    ids: &[String],
) -> AppResult<u64> {
    let key = key.as_ref();
    let commands = build_xdel_chunks(key, &unique_ids(ids))?;
    if commands.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "XDEL").await?;
    let mut executor = runtime.executor.lock().await;
    send_stream_chunks(
        &mut executor,
        commands,
        0,
        add_count,
        std::convert::identity,
        std::convert::identity,
        |deleted, error| partial_delete_fault(*deleted, error),
    )
    .await
}

/// XTRIM 的两种方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamTrimStrategy {
    /// 保留最新 N 条。
    MaxLen,
    /// 删除 ID 小于阈值的条目。Redis 6.2 起，能力 `xtrimMinId`。
    MinId,
}

fn invalid_threshold(strategy: &str, threshold: &str) -> AppError {
    AppError::coded(ErrorCode::StreamInvalidThreshold)
        .arg("strategy", strategy)
        .arg("threshold", threshold)
        .into()
}

fn build_xtrim(
    key: &[u8],
    strategy: StreamTrimStrategy,
    threshold: &str,
    approximate: bool,
    policy: Option<StreamRefPolicy>,
) -> AppResult<redis::Cmd> {
    let mut command = redis::cmd("XTRIM");
    command.arg(key);
    match strategy {
        StreamTrimStrategy::MaxLen => {
            if parse_decimal(threshold).is_none() {
                return Err(invalid_threshold("maxLen", threshold));
            }
            command.arg("MAXLEN");
        }
        StreamTrimStrategy::MinId => {
            // 只写毫秒时服务端按 <ms>-0 处理
            if parse_decimal(threshold).is_none() && parse_stream_id(threshold).is_none() {
                return Err(invalid_threshold("minId", threshold));
            }
            command.arg("MINID");
        }
    }
    // 精确模式什么都不写，不写 `=`：`=` 与 MINID 同在 6.2 加入，Redis 5 / 6.0 的
    // `MAXLEN = N` 是语法错误；不带运算符本来就是精确裁剪
    if approximate {
        command.arg("~");
    }
    command.arg(threshold);
    // 策略写在阈值（与 LIMIT）之后，见 COMMAND DOCS；写在阈值前面服务端把它当成阈值，报「不是整数」
    if let Some(policy) = policy {
        command.arg(policy.token());
    }
    Ok(command)
}

/// XTRIM，返回删除数。删到 0 条 key 仍然在（Stream 不随清空消失）。
///
/// `policy` 是 8.2 的引用策略（能力 `streamRefPolicy`）；不给时不写，行为同 `keepRef`。
/// `acked` 下删除数只算真正删掉的：还有组没读到或没确认的条目跳过（不删，也不挡住后面的），
/// 所以裁剪之后长度可能仍大于保留条数（e2e 实测）。
pub async fn stream_trim(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    strategy: StreamTrimStrategy,
    threshold: &str,
    approximate: bool,
    policy: Option<StreamRefPolicy>,
) -> AppResult<u64> {
    let key = key.as_ref();
    let command = build_xtrim(key, strategy, threshold, approximate, policy)?;
    let runtime = writable_runtime(state, connection_id, "XTRIM").await?;
    let by_id = strategy == StreamTrimStrategy::MinId;
    if by_id {
        capabilities::require(&runtime, CapabilityId::XtrimMinId)?;
    }
    if policy.is_some() {
        capabilities::require(&runtime, CapabilityId::StreamRefPolicy)?;
    }
    let mut executor = runtime.executor.lock().await;
    let mut result = executor.query_raw(command).await;
    // 策略先认：两者都带时服务端只回一句 syntax error，而策略（8.2）比 MINID（6.2）新得多，
    // 能力判错时多半是它。策略的判据是 XDELEX 这条命令，在 XTRIM 里它却是参数，按参数的口径认
    if policy.is_some() {
        result = capabilities::guard_argument(
            state,
            connection_id,
            &runtime,
            CapabilityId::StreamRefPolicy,
            result,
        );
    }
    if by_id {
        result = capabilities::guard(
            state,
            connection_id,
            &runtime,
            CapabilityId::XtrimMinId,
            result,
        );
    }
    let value = result?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

/* ── STREAM 消费组：确认与认领 ────────────────────────── */

/// 校验并分块拼 `XACK key group id…`。
fn build_xack_chunks(key: &[u8], group: &[u8], ids: &[String]) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "ack")?
        .map(|chunk| {
            let mut command = redis::cmd("XACK");
            command.arg(key).arg(group).arg(chunk);
            command
        })
        .collect())
}

/// 校验并分块拼 `XCLAIM key group consumer min-idle id… JUSTID`。
///
/// 只带 `JUSTID`：从界面上把消息转给另一个消费者是管理动作，不是一次投递，不该递增投递次数——
/// 投递次数是死信判断的依据，管理员挪一次就加一，会让消息更早进死信。
/// `IDLE` / `TIME` / `RETRYCOUNT` / `FORCE` / `LASTID` 是文档标明的内部参数，不发。
fn build_xclaim_chunks(
    key: &[u8],
    group: &[u8],
    consumer: &[u8],
    min_idle_ms: u64,
    ids: &[String],
) -> AppResult<Vec<redis::Cmd>> {
    // 服务端收空名字并真的建出一个叫 "" 的消费者，界面上它没法被认出来
    if consumer.is_empty() {
        return Err(stream_fault(ErrorCode::StreamInvalidConsumer));
    }
    Ok(stream_id_chunks(ids, "claim")?
        .map(|chunk| {
            let mut command = redis::cmd("XCLAIM");
            command
                .arg(key)
                .arg(group)
                .arg(consumer)
                .arg(min_idle_ms)
                .arg(chunk)
                .arg("JUSTID");
            command
        })
        .collect())
}

/// 一串 ID（`JUSTID` 的回复形状）。nil 当成空：老服务端对空结果有时回 nil。
/// 某一格不是字符串就整次报错 —— 悄悄跳过会让调用方少算一条已经发生的认领。
fn id_array(value: redis::Value, command: &str) -> AppResult<Vec<String>> {
    let items = match value {
        redis::Value::Array(items) => items,
        redis::Value::Nil => Vec::new(),
        _ => {
            return Err(AppError::RedisCommandFailed(format!(
                "{command} reply is malformed: not an array"
            )))
        }
    };
    items
        .iter()
        .map(|item| {
            optional_bytes(Some(item))
                .map(|id| String::from_utf8_lossy(&id).into_owned())
                .ok_or_else(|| {
                    AppError::RedisCommandFailed(format!(
                        "{command} reply is malformed: an ID is not a string"
                    ))
                })
        })
        .collect()
}

/// `XCLAIM … JUSTID` 的回复：认领到的 ID。不在 PEL 的、闲置不足 `min-idle` 的、
/// （7.0 起）条目已被删除的都不在里面。
fn absorb_claimed(claimed: &mut Vec<String>, value: redis::Value) -> AppResult<()> {
    claimed.extend(id_array(value, "XCLAIM")?);
    Ok(())
}

/// XACK 重复执行无害：已经确认过的不在 PEL 里，不计数也不报错。
fn partial_ack_fault(acked: u64, error: AppError) -> AppError {
    partial_stream_fault(ErrorCode::StreamAckPartial, &[("acked", acked)], error)
}

/// 已认领的那些闲置时间已经清零，按原来的最小闲置时间重试不会再认领它们一次。
fn partial_claim_fault(claimed: usize, error: AppError) -> AppError {
    partial_stream_fault(
        ErrorCode::StreamClaimPartial,
        &[("claimed", claimed as u64)],
        error,
    )
}

/// XACK，返回实际确认数：不在 PEL 里的（已被确认过、从未投递过）不计。
///
/// 组或 key 不存在时服务端回 0 而不报错（`XCLAIM` 则报 `NOGROUP`）；前端成功后会重读组表，
/// 组不在了在那一步认出来。
pub async fn stream_ack(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    ids: &[String],
) -> AppResult<u64> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let commands = build_xack_chunks(key, &group, &unique_ids(ids))?;
    if commands.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "XACK").await?;
    let mut executor = runtime.executor.lock().await;
    send_stream_chunks(
        &mut executor,
        commands,
        0,
        add_count,
        translate_group_error,
        std::convert::identity,
        |acked, error| partial_ack_fault(*acked, error),
    )
    .await
}

/// XCLAIM … JUSTID，返回认领到的 ID（按块的顺序拼接，块内是服务端的顺序）。
///
/// `min_idle_ms` 是乐观并发检查：闲置只会增长，除非这期间消息被重新投递或被别人认领，
/// 所以按读取时看到的闲置时间认领，等于「只认领我看到之后没人动过的」。
/// 目标消费者不存在时会被建出来；建出的时机随版本不同，见 doc/backend/ipc-contract.md「Stream 确认与认领」。
pub async fn stream_claim(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    consumer_base64: &str,
    min_idle_ms: u64,
    ids: &[String],
) -> AppResult<Vec<String>> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let consumer = decode_arg(consumer_base64)?;
    let commands = build_xclaim_chunks(key, &group, &consumer, min_idle_ms, &unique_ids(ids))?;
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let runtime = writable_runtime(state, connection_id, "XCLAIM").await?;
    let mut executor = runtime.executor.lock().await;
    send_stream_chunks(
        &mut executor,
        commands,
        Vec::new(),
        absorb_claimed,
        translate_group_error,
        std::convert::identity,
        |claimed, error| partial_claim_fault(claimed.len(), error),
    )
    .await
}

/* ── STREAM 消费组：组管理 ────────────────────────────── */

/// `XGROUP CREATE` / `SETID` 的位置：`$`（末尾）、`0`（开头）或完整的 `<ms>-<seq>`。
///
/// 服务端还收只写毫秒的 `<ms>`（按 `<ms>-0`），界面不用它：`0` 单独认，其余一律要完整 ID，
/// 少一种「看起来像什么、实际是什么」的形态。
fn check_group_position(id: &str) -> AppResult<()> {
    if id == "$" || id == "0" || parse_stream_id(id).is_some() {
        return Ok(());
    }
    Err(invalid_stream_id("groupPosition", id))
}

/// 拼 `XGROUP CREATE key group start`。
///
/// 不带 `MKSTREAM`：查看器开着说明 key 在；key 刚被别处删掉时报错，不悄悄建一个空 Stream。
/// 组名不能为空：各版本服务端都收空名字并真的建出一个叫 "" 的组（e2e 实测），界面上它没法被认出来。
/// 已经存在的空名字组照样能删、能设位置 —— 那是清理别处建出来的东西。
fn build_xgroup_create(key: &[u8], group: &[u8], start: &str) -> AppResult<redis::Cmd> {
    if group.is_empty() {
        return Err(stream_fault(ErrorCode::StreamInvalidGroup));
    }
    check_group_position(start)?;
    let mut command = redis::cmd("XGROUP");
    command.arg("CREATE").arg(key).arg(group).arg(start);
    Ok(command)
}

/// 拼 `XGROUP SETID key group id`。不发 7.0 的 `ENTRIESREAD`：它是服务端算 `lag` 用的内部状态，
/// 手填只会把 `lag` 算错。
fn build_xgroup_setid(key: &[u8], group: &[u8], id: &str) -> AppResult<redis::Cmd> {
    check_group_position(id)?;
    let mut command = redis::cmd("XGROUP");
    command.arg("SETID").arg(key).arg(group).arg(id);
    Ok(command)
}

/// XGROUP CREATE。`start` 决定这个组从哪里开始收：`$` 只收以后的新消息，`0` 把现有的全部消息
/// 投递给这个组，完整 ID 从它之后开始。重名报 `redis.stream_group_exists`，key 不存在报
/// `redis.stream_key_missing`（`translate_group_error`）。
pub async fn stream_create_group(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    start: &str,
) -> AppResult<()> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let command = build_xgroup_create(key, &group, start)?;
    let runtime = writable_runtime(state, connection_id, "XGROUP CREATE").await?;
    let mut executor = runtime.executor.lock().await;
    executor
        .query_raw(command)
        .await
        .map_err(translate_group_error)?;
    Ok(())
}

/// XGROUP DESTROY，整个组连同 PEL 一起丢弃。返回组是否存在过：组已经不在时服务端回 0 而不报错。
pub async fn stream_destroy_group(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
) -> AppResult<bool> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let runtime = writable_runtime(state, connection_id, "XGROUP DESTROY").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("XGROUP");
    command.arg("DESTROY").arg(key).arg(group);
    let value = executor
        .query_raw(command)
        .await
        .map_err(translate_group_error)?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0) > 0)
}

/// XGROUP SETID：改这个组的 last-delivered-id。不动 PEL —— 往回调，之间的消息会被再投递一次；
/// 往前调，之间的消息这个组再也收不到。
pub async fn stream_set_group_id(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    id: &str,
) -> AppResult<()> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let command = build_xgroup_setid(key, &group, id)?;
    let runtime = writable_runtime(state, connection_id, "XGROUP SETID").await?;
    let mut executor = runtime.executor.lock().await;
    executor
        .query_raw(command)
        .await
        .map_err(translate_group_error)?;
    Ok(())
}

/// XGROUP DELCONSUMER，返回随之丢弃的待确认数：它持有的消息直接从 PEL 抹掉，不转给别人。
/// 消费者不存在时回 0 而不报错。名字为空照样发：那是清理别处建出来的空名字消费者。
pub async fn stream_delete_consumer(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    consumer_base64: &str,
) -> AppResult<u64> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let consumer = decode_arg(consumer_base64)?;
    let runtime = writable_runtime(state, connection_id, "XGROUP DELCONSUMER").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("XGROUP");
    command.arg("DELCONSUMER").arg(key).arg(group).arg(consumer);
    let value = executor
        .query_raw(command)
        .await
        .map_err(translate_group_error)?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

/* ── STREAM 消费组：恢复与清理 ────────────────────────── */

/// `XAUTOCLAIM` 每一轮的 `COUNT`。服务端每轮至多扫 `COUNT × 10` 条 PEL，
/// 所以它同时是单条命令阻塞时间的上界。
const AUTOCLAIM_BATCH: usize = 100;
/// 一次 `redis_stream_autoclaim` 最多认领的条数。认领到的 ID 整串带回界面，与带 ID 清单的写命令同一个量级。
const MAX_AUTOCLAIM_LIMIT: usize = MAX_STREAM_BATCH_IDS;
/// 一次调用最多发几轮。满足闲置条件的消息稀疏时，一轮可能扫了 1000 条只认领到几条；
/// 设上限是为了一次点击的耗时有界（同 `BITPOS_SCAN_LIMIT`），没扫完就由前端从 `next` 接着做。
const MAX_AUTOCLAIM_ROUNDS: usize = 100;
/// `XAUTOCLAIM` 的游标回到它表示 PEL 已经扫完。
const AUTOCLAIM_DONE: &str = "0-0";

/// `redis_stream_autoclaim` 的结果。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamAutoclaimResult {
    /// 认领到的 ID，按轮的顺序拼接。
    pub claimed: Vec<String>,
    /// 条目已不存在、被服务端顺手从 PEL 清掉的 ID（7.0 起；6.2 恒空，那里它们照常被认领）。
    pub deleted: Vec<String>,
    /// 下一次从哪里接着扫；`0-0` 表示扫完了。
    pub next: String,
}

/// 一轮 `XAUTOCLAIM … JUSTID` 的回复。
#[derive(Debug, PartialEq, Eq)]
struct AutoclaimRound {
    next: String,
    claimed: Vec<String>,
    deleted: Vec<String>,
}

fn malformed_xautoclaim(what: &str) -> AppError {
    AppError::RedisCommandFailed(format!("XAUTOCLAIM reply is malformed: {what}"))
}

/// `[next, claimed, deleted]`（7.0+）或 `[next, claimed]`（6.2）。`JUSTID` 下第二格是一串 ID（e2e 实测）。
fn parse_xautoclaim(value: redis::Value) -> AppResult<AutoclaimRound> {
    let redis::Value::Array(parts) = value else {
        return Err(malformed_xautoclaim("not an array"));
    };
    if !(2..=3).contains(&parts.len()) {
        return Err(malformed_xautoclaim("does not have two or three parts"));
    }
    let mut parts = parts.into_iter();
    let next = parts
        .next()
        .and_then(|cursor| optional_bytes(Some(&cursor)))
        .map(|cursor| String::from_utf8_lossy(&cursor).into_owned())
        .ok_or_else(|| malformed_xautoclaim("the cursor is not a string"))?;
    let claimed = id_array(parts.next().unwrap_or(redis::Value::Nil), "XAUTOCLAIM")?;
    let deleted = match parts.next() {
        Some(deleted) => id_array(deleted, "XAUTOCLAIM")?,
        None => Vec::new(),
    };
    Ok(AutoclaimRound {
        next,
        claimed,
        deleted,
    })
}

/// 拼命令之前就能拒绝的：空消费者名（服务端会真的建出一个叫空串的消费者，同 `build_xclaim_chunks`）、
/// 不完整的起点、越界的上限。
fn check_autoclaim(consumer: &[u8], start: &str, limit: usize) -> AppResult<()> {
    if consumer.is_empty() {
        return Err(stream_fault(ErrorCode::StreamInvalidConsumer));
    }
    if parse_stream_id(start).is_none() {
        return Err(invalid_stream_id("autoclaimStart", start));
    }
    if limit == 0 || limit > MAX_AUTOCLAIM_LIMIT {
        return Err(AppError::coded(ErrorCode::StreamInvalidCount)
            .arg("what", "autoclaim")
            .arg("max", MAX_AUTOCLAIM_LIMIT)
            .arg("count", limit)
            .into());
    }
    Ok(())
}

/// 拼一轮 `XAUTOCLAIM key group consumer min-idle start COUNT n JUSTID`。
///
/// 只带 `JUSTID`，理由同 `build_xclaim_chunks`：管理员挪消息不是一次投递，不该递增投递次数。
fn build_xautoclaim(
    key: &[u8],
    group: &[u8],
    consumer: &[u8],
    min_idle_ms: u64,
    start: &str,
    count: usize,
) -> redis::Cmd {
    let mut command = redis::cmd("XAUTOCLAIM");
    command
        .arg(key)
        .arg(group)
        .arg(consumer)
        .arg(min_idle_ms)
        .arg(start)
        .arg("COUNT")
        .arg(count)
        .arg("JUSTID");
    command
}

/// 已经认领了一些之后的失败。已认领的闲置时间已经清零，`JUSTID` 也不加投递次数，所以重做是安全的。
fn partial_autoclaim_fault(done: &StreamAutoclaimResult, error: AppError) -> AppError {
    partial_stream_fault(
        ErrorCode::StreamAutoclaimPartial,
        &[
            ("claimed", done.claimed.len() as u64),
            ("cleaned", done.deleted.len() as u64),
        ],
        error,
    )
}

/// XAUTOCLAIM … JUSTID：从 `start` 起扫这个组的 PEL，把闲置至少 `min_idle_ms` 的认领给 `consumer`。
///
/// 循环发，直到游标回到 `0-0`、认领数到 `limit`（最后一轮的 `COUNT` 取剩余量），或轮数到
/// `MAX_AUTOCLAIM_ROUNDS`；返回 `next` 让前端接着做。每轮单独借一次连接，轮与轮之间交互命令可以插队。
///
/// 第一轮就失败原样返回（经 `translate_group_error`）；之后失败报 `redis.stream_autoclaim_partial`，
/// 只说已认领的部分 —— 前几轮已经生效，不能当没发生。回复形状不对同样按中途失败报。
/// 目标消费者不存在时会被建出来。
#[allow(clippy::too_many_arguments)]
pub async fn stream_autoclaim(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    consumer_base64: &str,
    min_idle_ms: u64,
    start: &str,
    limit: usize,
) -> AppResult<StreamAutoclaimResult> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let consumer = decode_arg(consumer_base64)?;
    check_autoclaim(&consumer, start, limit)?;
    let runtime = writable_runtime(state, connection_id, "XAUTOCLAIM").await?;
    capabilities::require(&runtime, CapabilityId::Xautoclaim)?;

    let mut done = StreamAutoclaimResult {
        next: start.to_string(),
        ..Default::default()
    };
    // 游标只往前走，同一条按说不会被报两次；万一服务端重复报，悬空引用的计数也不能翻倍
    let mut seen_deleted = std::collections::HashSet::new();
    for round in 0..MAX_AUTOCLAIM_ROUNDS {
        // 认领数到 limit 时循环已经停了；万一服务端回得比 COUNT 多，这里也不下溢、不发 COUNT 0
        // （已认领的照实带回，不截断 —— 那些消息确实已经转给了 consumer）
        let remaining = limit.saturating_sub(done.claimed.len());
        if remaining == 0 {
            break;
        }
        let count = AUTOCLAIM_BATCH.min(remaining);
        let command = build_xautoclaim(key, &group, &consumer, min_idle_ms, &done.next, count);
        let reply = {
            let mut executor = runtime.executor.lock().await;
            executor.query_raw(command).await
        };
        let reply = capabilities::guard(
            state,
            connection_id,
            &runtime,
            CapabilityId::Xautoclaim,
            reply,
        );
        let parsed = match reply {
            Ok(value) => parse_xautoclaim(value),
            Err(error) if round == 0 => return Err(translate_group_error(error)),
            Err(error) => Err(translate_group_error(error)),
        };
        let parsed = parsed.map_err(|error| partial_autoclaim_fault(&done, error))?;
        done.claimed.extend(parsed.claimed);
        for id in parsed.deleted {
            if seen_deleted.insert(id.clone()) {
                done.deleted.push(id);
            }
        }
        done.next = parsed.next;
        if done.next == AUTOCLAIM_DONE || done.claimed.len() >= limit {
            break;
        }
    }
    Ok(done)
}

/// XNACK 的三种模式，只差在投递次数：`silent` 减一（撤销这次投递），`fail` 不变，
/// `fatal` 置为 `LLONG_MAX`（永久失败的标记）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamNackMode {
    Silent,
    Fail,
    Fatal,
}

impl StreamNackMode {
    fn token(self) -> &'static str {
        match self {
            StreamNackMode::Silent => "SILENT",
            StreamNackMode::Fail => "FAIL",
            StreamNackMode::Fatal => "FATAL",
        }
    }
}

/// 校验并分块拼 `XNACK key group MODE IDS n id…`。
///
/// 不发 `RETRYCOUNT` / `FORCE`：文档标明是内部参数。
fn build_xnack_chunks(
    key: &[u8],
    group: &[u8],
    mode: StreamNackMode,
    ids: &[String],
) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "nack")?
        .map(|chunk| {
            let mut command = redis::cmd("XNACK");
            command
                .arg(key)
                .arg(group)
                .arg(mode.token())
                .arg("IDS")
                .arg(chunk.len())
                .arg(chunk);
            command
        })
        .collect())
}

/// 重复释放不是无害的：`silent` 每次都把投递次数再减一。已释放的持有者为空，重新加载后看得出来。
fn partial_nack_fault(released: u64, error: AppError) -> AppError {
    partial_stream_fault(
        ErrorCode::StreamNackPartial,
        &[("released", released)],
        error,
    )
}

/// 第一块（或唯一一块）超时、断线：这一块可能已经释放了，和中途失败同一个风险，但一条都确认不了。
/// 不算中途失败（不是 `_partial`）：一条都没确认。原错误进 `cause`；前端对它和对原错误
/// （超时、断线都是 `redis.command_failed`）一样处理 —— 不在「写之前就被拒」的名单里，整体重读。
fn unknown_nack_fault(error: AppError) -> AppError {
    AppError::coded(ErrorCode::StreamNackOutcomeUnknown)
        .cause(&error)
        .into()
}

/// XNACK，返回放回 PEL 的条数：不在 PEL 里的不计。已经没有持有者的照样计（再释放一次）。
///
/// 成功后这些消息没有持有者、最后投递时间置 0（之后任何认领都能立刻拿到），排到 PEL 头部优先再投递；
/// 不从 PEL 移除。组或 key 不存在报 `NOGROUP`（`translate_group_error`）。
pub async fn stream_nack(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    ids: &[String],
    mode: StreamNackMode,
) -> AppResult<u64> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let commands = build_xnack_chunks(key, &group, mode, &unique_ids(ids))?;
    if commands.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "XNACK").await?;
    capabilities::require(&runtime, CapabilityId::Xnack)?;
    let result = {
        let mut executor = runtime.executor.lock().await;
        send_stream_chunks(
            &mut executor,
            commands,
            0,
            add_count,
            translate_group_error,
            unknown_nack_fault,
            |released, error| partial_nack_fault(*released, error),
        )
        .await
    };
    // 第一块的「不认识这条命令」原样穿过 translate_group_error，在这里降级；之后的块失败已经是 nack_partial
    capabilities::guard(state, connection_id, &runtime, CapabilityId::Xnack, result)
}

/* ── STREAM：带引用策略的删除（XACKDEL、XDELEX，8.2） ── */

/// 删除条目时怎么处理各消费组 PEL 里对它的引用（`XACKDEL` / `XDELEX` / `XTRIM`，Redis 8.2 起）。
/// `XDEL` 与不带策略的 `XTRIM` 都是 `keepRef`：删了条目、PEL 里的引用悬空，消费者之后认领到的是空条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamRefPolicy {
    /// 删除条目，保留所有组 PEL 里的引用。
    KeepRef,
    /// 删除条目，并从所有组的 PEL 里移除对它的引用。
    DelRef,
    /// 只删除已被所有组读取并确认的条目；还有组没读到或没确认的留着。
    Acked,
}

impl StreamRefPolicy {
    fn token(self) -> &'static str {
        match self {
            StreamRefPolicy::KeepRef => "KEEPREF",
            StreamRefPolicy::DelRef => "DELREF",
            StreamRefPolicy::Acked => "ACKED",
        }
    }
}

/// 逐 ID 的结局，按回复码的**值**直译。两个命令的文档里回复码列出的顺序不同，按位置猜会译反。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamDeleteOutcome {
    /// 1：删掉了（`XACKDEL` 是确认并删掉了）。
    Deleted,
    /// -1：`XDELEX` 是流里没有这个 ID；`XACKDEL` 是这个组的 PEL 里没有它（流里有也一样）——
    /// 既没确认也没删。组不存在时 `XACKDEL` 也是逐个回 -1，不报 `NOGROUP`（e2e 实测）。
    Missing,
    /// 2：`acked` 下还有组没读到或没确认，条目留着（`XACKDEL` 已经从这个组的 PEL 里确认掉了）。
    Referenced,
}

fn malformed_outcomes(command: &str, what: &str) -> AppError {
    AppError::RedisCommandFailed(format!("{command} reply is malformed: {what}"))
}

/// 一块的逐 ID 回复并进累计。这一块的 ID 数是 `min(STREAM_ID_CHUNK, 余量)`：块按
/// `stream_id_chunks` 的顺序发，前面每一块都恰好并进了自己的格数。格数不符、认不出的码整块报错
/// （中途失败）——少一格、多一格，后面每一个 ID 的结局都会错位。
fn absorb_outcomes(
    outcomes: &mut Vec<StreamDeleteOutcome>,
    value: redis::Value,
    total: usize,
    command: &str,
) -> AppResult<()> {
    let expected = STREAM_ID_CHUNK.min(total - outcomes.len());
    let redis::Value::Array(items) = value else {
        return Err(malformed_outcomes(command, "not an array"));
    };
    if items.len() != expected {
        return Err(malformed_outcomes(
            command,
            &format!("{} replies for {expected} IDs", items.len()),
        ));
    }
    let chunk = items
        .iter()
        .map(|item| match item {
            redis::Value::Int(1) => Ok(StreamDeleteOutcome::Deleted),
            redis::Value::Int(-1) => Ok(StreamDeleteOutcome::Missing),
            redis::Value::Int(2) => Ok(StreamDeleteOutcome::Referenced),
            other => Err(malformed_outcomes(
                command,
                &format!("unexpected code {other:?}"),
            )),
        })
        .collect::<AppResult<Vec<_>>>()?;
    outcomes.extend(chunk);
    Ok(())
}

/// 校验并分块拼 `XACKDEL key group POLICY IDS n id…`。策略总是写出来（`keepRef` 也写），
/// 与界面上摆出的命令形状一致。
fn build_xackdel_chunks(
    key: &[u8],
    group: &[u8],
    policy: StreamRefPolicy,
    ids: &[String],
) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "ackDelete")?
        .map(|chunk| {
            let mut command = redis::cmd("XACKDEL");
            command
                .arg(key)
                .arg(group)
                .arg(policy.token())
                .arg("IDS")
                .arg(chunk.len())
                .arg(chunk);
            command
        })
        .collect())
}

/// 校验并分块拼 `XDELEX key POLICY IDS n id…`。
fn build_xdelex_chunks(
    key: &[u8],
    policy: StreamRefPolicy,
    ids: &[String],
) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "delete")?
        .map(|chunk| {
            let mut command = redis::cmd("XDELEX");
            command
                .arg(key)
                .arg(policy.token())
                .arg("IDS")
                .arg(chunk.len())
                .arg(chunk);
            command
        })
        .collect())
}

/// 中途失败只报已确认的部分。两条命令重复执行都无害：已经删掉（或已经确认掉）的第二次回 -1。
fn partial_outcomes_fault(
    code: ErrorCode,
    outcomes: &[StreamDeleteOutcome],
    error: AppError,
) -> AppError {
    let deleted = outcomes
        .iter()
        .filter(|outcome| **outcome == StreamDeleteOutcome::Deleted)
        .count();
    partial_stream_fault(
        code,
        &[
            ("processed", outcomes.len() as u64),
            ("deleted", deleted as u64),
        ],
        error,
    )
}

/// XACKDEL：在这个组里确认这些消息，并按 `policy` 删除条目。逐 ID 回结局，顺序同 `ids`。
///
/// 组或 key 不存在时不报错，逐个回 `missing`（同 `XACK` 回 0）；前端成功后重读组表才认得出来。
/// 一次至多 `MAX_STREAM_BATCH_IDS` 个，分块与中途失败同 `XACK`。依赖能力 `xackdel`。
pub async fn stream_ack_delete(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    ids: &[String],
    policy: StreamRefPolicy,
) -> AppResult<Vec<StreamDeleteOutcome>> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let commands = build_xackdel_chunks(key, &group, policy, ids)?;
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let runtime = writable_runtime(state, connection_id, "XACKDEL").await?;
    capabilities::require(&runtime, CapabilityId::Xackdel)?;
    let total = ids.len();
    let result = {
        let mut executor = runtime.executor.lock().await;
        send_stream_chunks(
            &mut executor,
            commands,
            Vec::with_capacity(total),
            |outcomes, value| absorb_outcomes(outcomes, value, total, "XACKDEL"),
            translate_group_error,
            std::convert::identity,
            |outcomes, error| {
                partial_outcomes_fault(ErrorCode::StreamAckDeletePartial, outcomes, error)
            },
        )
        .await
    };
    // 第一块的「不认识这条命令」原样穿过 translate_group_error，在这里降级
    capabilities::guard(
        state,
        connection_id,
        &runtime,
        CapabilityId::Xackdel,
        result,
    )
}

/// XDELEX：按 `policy` 删除条目。逐 ID 回结局，顺序同 `ids`。key 不存在时逐个回 `missing`。
///
/// 一次至多 `MAX_STREAM_BATCH_IDS` 个，分块与中途失败同 `XDEL`。依赖能力 `streamRefPolicy`。
pub async fn stream_delete_ex(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    ids: &[String],
    policy: StreamRefPolicy,
) -> AppResult<Vec<StreamDeleteOutcome>> {
    let key = key.as_ref();
    let commands = build_xdelex_chunks(key, policy, ids)?;
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let runtime = writable_runtime(state, connection_id, "XDELEX").await?;
    capabilities::require(&runtime, CapabilityId::StreamRefPolicy)?;
    let total = ids.len();
    let result = {
        let mut executor = runtime.executor.lock().await;
        send_stream_chunks(
            &mut executor,
            commands,
            Vec::with_capacity(total),
            |outcomes, value| absorb_outcomes(outcomes, value, total, "XDELEX"),
            std::convert::identity,
            std::convert::identity,
            |outcomes, error| {
                partial_outcomes_fault(ErrorCode::StreamDeleteExPartial, outcomes, error)
            },
        )
        .await
    };
    capabilities::guard(
        state,
        connection_id,
        &runtime,
        CapabilityId::StreamRefPolicy,
        result,
    )
}

/* ── 按定位符重取完整值 ───────────────────────────────── */

/// 一个值在库里的定位符。
///
/// **这不是 `redis_get_key_detail` 的覆辙。** 那个撑不住是因为它把三种不同的
/// **分页语义**（游标 / 下标 / ID 区间）塞进一个签名：参数互斥、返回形状随类型变。
/// 这里是**同一个语义**（按定位符取单个完整值）的几种定位形态，返回形状恒定是
/// `RedisText`，是真正的 sum type。
///
/// **没有 Set / ZSet 变体，而且补不出来**：集合成员本身既是值又是定位符，
/// 要精确定位它得先有完整成员，而你正是因为它被截断了才要重取。这是 Redis 的
/// 数据模型而不是实现偷懒，界面上要如实说出这个原因。
/// 两条都见 `doc/backend/ipc-contract.md`「完整值重取」。
#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ValueRef {
    String {
        key_base64: String,
    },
    HashField {
        key_base64: String,
        /// field 可以是任意字节，所以跟写入参数一样走 base64。
        field_base64: String,
    },
    ListIndex {
        key_base64: String,
        index: i64,
    },
    /// 按 entry 内的**下标**定位：字段允许重名，按名字会取到第一个同名字段。
    /// `field_base64` 只用来校验该位置的字段名 —— key 被删掉再用显式 ID 重建后，
    /// 同一个 `id + index` 会指向另一条内容。
    StreamField {
        key_base64: String,
        id: String,
        index: usize,
        field_base64: String,
    },
    /// JSON 字符串节点：key + 路径段。目标已不是字符串报 `redis.json_node_changed`，不回空值。
    /// 读法在 `json::get_full_string`，见 doc/backend/json.md「大字符串」。
    Json {
        key_base64: String,
        path: Vec<super::json::JsonSegment>,
    },
}

/// 成员定位符 → 一条只读命令。
///
/// 单独抽出来是为了能单测：命令名或参数顺序错了，`get_full_value` 只会
/// 安静地回一个空值，而单元测试能看见。
fn full_value_command(target: &ValueRef) -> AppResult<redis::Cmd> {
    match target {
        // string 不在这里：整值 GET 对大 key 是服务端内存放大 + 必超时，
        // `get_full_value` 把它分流进 `windowed_string_value` 的窗口路径。
        // 这一臂只防直接调用 —— 谁想加回 GET，先看 `string_window_probe`。
        ValueRef::String { .. } => Err(AppError::InvalidCommand(
            "string locators take the windowed pipeline path".into(),
        )),
        // 两批读取（先确认还是字符串再 GET），在 `json::get_full_string`
        ValueRef::Json { .. } => Err(AppError::InvalidCommand(
            "json locators take the json read path".into(),
        )),
        ValueRef::HashField {
            key_base64,
            field_base64,
        } => {
            let key = decode_key(key_base64)?;
            // 必须按原始字节发：拿界面上显示的那串十六进制去 HGET，取回来的永远是 nil
            let field = decode_arg(field_base64)?;
            let mut command = redis::cmd("HGET");
            command.arg(key).arg(field);
            Ok(command)
        }
        ValueRef::ListIndex { key_base64, index } => {
            let key = decode_key(key_base64)?;
            let mut command = redis::cmd("LINDEX");
            command.arg(key).arg(*index);
            Ok(command)
        }
        ValueRef::StreamField {
            key_base64,
            id,
            field_base64,
            ..
        } => {
            let key = decode_key(key_base64)?;
            // `-` / `+` 之类的区间端点会取到别的条目，只收完整 ID
            if parse_stream_id(id).is_none() {
                return Err(invalid_stream_id("entry", id));
            }
            // 字段名在取回后才比较（`stream_field_value`），这里只让坏的 base64 先失败
            decode_arg(field_base64)?;
            // XRANGE 是 entry 粒度的：整条搬回来再取一格，上限只保护 IPC
            let mut command = redis::cmd("XRANGE");
            command.arg(key).arg(id).arg(id).arg("COUNT").arg(1);
            Ok(command)
        }
    }
}

/// `XRANGE id id COUNT 1` 的回复 → 第 `index` 对字段的值。
///
/// 三种对不上都报错，**绝不回空值**：空值在抽屉里看起来就是「这个字段是空串」，
/// 而 `hashField` 取到 nil 回空值那条路在这里不成立。
fn stream_field_value(
    reply: redis::Value,
    index: usize,
    expected_field: &[u8],
) -> AppResult<RedisText> {
    let rows = match reply {
        redis::Value::Array(rows) => rows,
        _ => Vec::new(),
    };
    let Some(redis::Value::Array(mut parts)) = rows.into_iter().next() else {
        return Err(stream_fault(ErrorCode::StreamEntryMissing));
    };
    let fields = if parts.len() >= 2 {
        as_map_entries(parts.swap_remove(1))
    } else {
        Vec::new()
    };
    let pair = index
        .checked_mul(2)
        .and_then(|at| Some((fields.get(at)?, fields.get(at + 1)?)));
    let Some((name, value)) = pair else {
        return Err(stream_fault(ErrorCode::StreamFieldMissing));
    };
    if optional_bytes(Some(name)).as_deref() != Some(expected_field) {
        return Err(stream_fault(ErrorCode::StreamFieldMismatch));
    }
    let bytes = optional_bytes(Some(value)).unwrap_or_default();
    Ok(text_from_bytes_limited(&bytes, FULL_VALUE_LIMIT))
}

/// 按定位符取回单个值，上限 `FULL_VALUE_LIMIT`。
///
/// `total_bytes` 的契约不动：重取成功 → `None` → 允许保存；仍然超限 → 非空 →
/// 仍然只读。与 `doc/backend/ipc-contract.md`「截断契约」自洽。
pub async fn get_full_value(
    state: &AppState,
    connection_id: &str,
    target: &ValueRef,
) -> AppResult<RedisText> {
    // string 走与 get_string_value 同一条窗口路径，只是上限放大到
    // FULL_VALUE_LIMIT；成员值没有范围读命令，仍是取回后截断
    if let ValueRef::String { key_base64 } = target {
        let key = decode_key(key_base64)?;
        let runtime = session_runtime(state, connection_id).await?;
        let mut executor = runtime.executor.lock().await;
        return windowed_string_value(&mut executor, &key, FULL_VALUE_LIMIT).await;
    }
    if let ValueRef::Json { key_base64, path } = target {
        return super::json::get_full_string(state, connection_id, key_base64, path).await;
    }
    // 命令先拼好：base64 是坏的就该在借到连接之前失败
    let command = full_value_command(target)?;
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    let value = executor.query_raw(command).await?;
    if let ValueRef::StreamField {
        index,
        field_base64,
        ..
    } = target
    {
        return stream_field_value(value, *index, &decode_arg(field_base64)?);
    }
    Ok(optional_bytes(Some(&value))
        .map(|bytes| text_from_bytes_limited(&bytes, FULL_VALUE_LIMIT))
        .unwrap_or_default())
}

/* ── 会话级信息 ───────────────────────────────────────── */

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseInfo {
    pub index: i64,
    /// `INFO keyspace` 里见到的 key 数；该库为空时不出现，此处为 `None`。
    pub keys: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMemory {
    pub used: Option<String>,
    /// `maxmemory` 为 0 表示不限制，这时给 `None` 而不是 "0B"。
    pub max: Option<String>,
}

fn parse_info_field<'a>(info: &'a str, field: &str) -> Option<&'a str> {
    info.lines()
        .find_map(|line| line.trim().strip_prefix(field)?.strip_prefix(':'))
        .map(str::trim)
}

/// DB 列表。
///
/// `CONFIG GET databases` 是正解；它拿不到时（旧版只读守卫、ACL、
/// `rename-command`）退回 `INFO keyspace` 见到的最大下标，再兜底 16。
/// 这个回退链 v0.1 在前端 —— 它需要知道"CONFIG 可能被拒"这件后端的事。
pub async fn get_database_list(
    state: &AppState,
    connection_id: &str,
) -> AppResult<Vec<DatabaseInfo>> {
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    // 集群只有 db0，SELECT 在集群下本来就不可用。
    if executor.is_cluster() {
        return Ok(vec![DatabaseInfo {
            index: 0,
            keys: None,
        }]);
    }

    let mut keyspace = redis::cmd("INFO");
    keyspace.arg("keyspace");
    let info = executor
        .query_raw(keyspace)
        .await
        .ok()
        .and_then(|value| optional_bytes(Some(&value)))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();

    let mut sizes = std::collections::BTreeMap::new();
    for line in info.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("db") else {
            continue;
        };
        let Some((index, stats)) = rest.split_once(':') else {
            continue;
        };
        let Ok(index) = index.parse::<i64>() else {
            continue;
        };
        let keys = stats
            .split(',')
            .find_map(|part| part.trim().strip_prefix("keys="))
            .and_then(|value| value.parse::<u64>().ok());
        if let Some(keys) = keys {
            sizes.insert(index, keys);
        }
    }

    let mut config = redis::cmd("CONFIG");
    config.arg("GET").arg("databases");
    let configured = executor
        .query_raw(config)
        .await
        .ok()
        .map(as_map_entries)
        .and_then(|entries| optional_bytes(entries.get(1)))
        .and_then(|bytes| String::from_utf8_lossy(&bytes).parse::<i64>().ok())
        .filter(|total| *total > 0);

    let total = configured.unwrap_or_else(|| {
        let max_seen = sizes.keys().copied().max().unwrap_or(0);
        (max_seen + 1).max(16)
    });

    Ok((0..total)
        .map(|index| DatabaseInfo {
            index,
            keys: sizes.get(&index).copied(),
        })
        .collect())
}

pub async fn get_server_memory(state: &AppState, connection_id: &str) -> AppResult<ServerMemory> {
    let runtime = session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;

    let mut command = redis::cmd("INFO");
    command.arg("memory");
    let info = optional_bytes(Some(&executor.query_raw(command).await?))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();

    Ok(ServerMemory {
        used: parse_info_field(&info, "used_memory_human").map(str::to_string),
        max: parse_info_field(&info, "maxmemory_human")
            .filter(|value| *value != "0B")
            .map(str::to_string),
    })
}

/* ── key 级写操作 ─────────────────────────────────────── */

/// 三种模式各自对应的命令名。`TtlMode` 的定义在 `models.rs` —— 它是 IPC 契约类型。
pub fn ttl_command_name(mode: TtlMode) -> &'static str {
    match mode {
        TtlMode::Persist => "PERSIST",
        TtlMode::Relative => "EXPIRE",
        TtlMode::Absolute => "EXPIREAT",
    }
}

/// 拼一条 TTL 命令。
///
/// 单 key（`set_key_ttl`）与批量（`task::run_batch_ttl_task`）共用这一份 ——
/// 两边各拼一份的话，条件 flag 的位置、缺值的报错、`PERSIST` 不带参数这些
/// 细节迟早会漂开。
pub fn build_ttl_command(
    mode: TtlMode,
    key: &[u8],
    value: Option<i64>,
    condition: Option<TtlCondition>,
) -> AppResult<redis::Cmd> {
    let mut command = redis::cmd(ttl_command_name(mode));
    command.arg(key);

    if matches!(mode, TtlMode::Persist) {
        // PERSIST 没有条件 flag。前端选「不过期」时条件区整块禁用，
        // 这里是同一条规则的后端一侧。
        if condition.is_some() {
            return Err(AppError::InvalidCommand(
                "PERSIST does not take a condition".into(),
            ));
        }
        return Ok(command);
    }

    let value = value
        .ok_or_else(|| AppError::InvalidCommand("A TTL value is required for this mode".into()))?;
    command.arg(value);

    if let Some(condition) = condition {
        command.arg(match condition {
            TtlCondition::Nx => "NX",
            TtlCondition::Xx => "XX",
            TtlCondition::Gt => "GT",
            TtlCondition::Lt => "LT",
        });
    }
    Ok(command)
}

pub async fn set_key_ttl(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    mode: TtlMode,
    value: Option<i64>,
) -> AppResult<()> {
    let key = key.as_ref();
    let command = build_ttl_command(mode, key, value, None)?;
    let runtime = writable_runtime(state, connection_id, ttl_command_name(mode)).await?;
    let mut executor = runtime.executor.lock().await;
    executor.query_raw(command).await?;
    Ok(())
}

pub async fn rename_key(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    new_key: impl AsRef<[u8]>,
) -> AppResult<()> {
    let key = key.as_ref();
    let new_key = new_key.as_ref();
    if new_key.is_empty() {
        return Err(AppError::coded(ErrorCode::KeyNameEmpty).into());
    }
    let runtime = writable_runtime(state, connection_id, "RENAME").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("RENAME");
    command.arg(key).arg(new_key);
    executor.query_raw(command).await?;
    Ok(())
}

pub async fn delete_keys<K: AsRef<[u8]>>(
    state: &AppState,
    connection_id: &str,
    keys: &[K],
) -> AppResult<u64> {
    if keys.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "DEL").await?;
    let mut executor = runtime.executor.lock().await;

    // 集群下多个 key 可能跨槽位，DEL 不能一条打包发；逐条发是唯一安全的做法。
    if executor.is_cluster() && keys.len() > 1 {
        let mut deleted = 0;
        for key in keys {
            let mut command = redis::cmd("DEL");
            command.arg(key.as_ref());
            let value = executor.query_raw(command).await?;
            deleted +=
                crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0);
        }
        return Ok(deleted);
    }

    let mut command = redis::cmd("DEL");
    for key in keys {
        command.arg(key.as_ref());
    }
    let value = executor.query_raw(command).await?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn exclusive_stream_bounds_become_adjacent_ids() {
        assert_eq!(close_exclusive_bound("(5-3", true).as_deref(), Some("5-4"));
        assert_eq!(close_exclusive_bound("(5-3", false).as_deref(), Some("5-2"));
        // 序号溢出 / 借位跨到相邻毫秒
        assert_eq!(
            close_exclusive_bound("(5-18446744073709551615", true).as_deref(),
            Some("6-0")
        );
        assert_eq!(
            close_exclusive_bound("(5-0", false).as_deref(),
            Some("4-18446744073709551615")
        );
        // 两端都到头：区间必然为空
        assert_eq!(close_exclusive_bound("(0-0", false), None);
        assert_eq!(
            close_exclusive_bound("(18446744073709551615-18446744073709551615", true),
            None
        );
    }

    #[test]
    fn non_exclusive_or_unparsable_stream_bounds_pass_through() {
        for bound in ["-", "+", "5-3", "5", "(5", "(abc-1"] {
            assert_eq!(close_exclusive_bound(bound, true).as_deref(), Some(bound));
            assert_eq!(close_exclusive_bound(bound, false).as_deref(), Some(bound));
        }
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
    fn reads_info_fields_by_name() {
        let info = "# Memory\r\nused_memory_human:1.25M\r\nmaxmemory_human:0B\r\n";
        assert_eq!(parse_info_field(info, "used_memory_human"), Some("1.25M"));
        assert_eq!(parse_info_field(info, "maxmemory_human"), Some("0B"));
        assert_eq!(parse_info_field(info, "missing_field"), None);
    }

    /// `used_memory` 是 `used_memory_human` 的前缀，按前缀匹配会取错行。
    #[test]
    fn info_field_lookup_does_not_match_a_longer_field_name() {
        let info = "used_memory_human:1.25M\r\nused_memory:1310720\r\n";
        assert_eq!(parse_info_field(info, "used_memory"), Some("1310720"));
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

    /* ── 按定位符重取完整值 ───────────────────────────── */

    fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn each_member_locator_maps_to_its_own_read_command() {
        for (target, name) in [
            (
                ValueRef::HashField {
                    key_base64: general_purpose::STANDARD.encode("user:1"),
                    field_base64: "YQ==".into(),
                },
                "HGET",
            ),
            (
                ValueRef::ListIndex {
                    key_base64: general_purpose::STANDARD.encode("user:1"),
                    index: 3,
                },
                "LINDEX",
            ),
        ] {
            let command = full_value_command(&target).expect("command should build");
            assert!(
                packed(&command).contains(name),
                "{name} missing from {:?}",
                packed(&command)
            );
        }
    }

    /// string 定位符不许退回整值 GET —— 那是服务端内存放大 + 必超时，
    /// 它只能走 `windowed_string_value` 的窗口路径。
    #[test]
    fn a_string_locator_never_becomes_a_full_get() {
        let target = ValueRef::String {
            key_base64: general_purpose::STANDARD.encode("user:1"),
        };
        assert!(full_value_command(&target).is_err());
    }

    /// GETRANGE 的区间是闭区间：limit 1024 的末下标是 1023，
    /// 写成 1024 会安静地多搬一个字节。
    #[test]
    fn the_window_probe_asks_for_the_length_and_a_closed_range() {
        let packed =
            String::from_utf8_lossy(&string_window_probe(b"user:1", 0, 1024).get_packed_pipeline())
                .to_string();
        assert!(packed.contains("STRLEN"));
        assert!(packed.contains("GETRANGE"));
        assert!(packed.contains("1023"));
        assert!(!packed.contains("1024"));
    }

    /// 位图窗口从任意字节起：`GETRANGE 4096 8191`，末下标同样是闭区间。
    #[test]
    fn the_bitmap_window_probe_starts_at_the_offset_and_stays_closed() {
        let packed = String::from_utf8_lossy(
            &string_window_probe(b"sign:1", 4096, 4096).get_packed_pipeline(),
        )
        .to_string();
        assert!(packed.contains("4096"));
        assert!(packed.contains("8191"));
        assert!(!packed.contains("8192"));
    }

    #[test]
    fn setbit_offsets_stop_at_two_to_the_32_minus_one() {
        assert!(check_setbit_offset(0).is_ok());
        assert!(check_setbit_offset(4_294_967_295).is_ok());
        assert!(matches!(
            check_setbit_offset(4_294_967_296),
            Err(AppError::InvalidCommand(_))
        ));
        assert!(check_bit(1).is_ok());
        assert!(matches!(check_bit(2), Err(AppError::InvalidCommand(_))));
    }

    #[test]
    fn byte_chunks_are_closed_ranges_that_cover_the_span_exactly() {
        assert_eq!(byte_chunks(0, 0, 10), Vec::<(u64, u64)>::new());
        assert_eq!(byte_chunks(5, 3, 10), Vec::<(u64, u64)>::new());
        assert_eq!(byte_chunks(0, 10, 10), vec![(0, 9)]);
        assert_eq!(byte_chunks(0, 25, 10), vec![(0, 9), (10, 19), (20, 24)]);
        assert_eq!(byte_chunks(7, 21, 10), vec![(7, 16), (17, 20)]);
    }

    /// 每次最多 16 块（16 MiB），块边界从起点算，`end` 一律显式。
    #[test]
    fn bitpos_scans_at_most_sixteen_mebibytes_per_call() {
        const MIB: u64 = 1024 * 1024;
        let ranges = bitpos_ranges(4096, 100 * MIB);
        assert_eq!(ranges.len(), 16);
        assert_eq!(ranges[0], (4096, 4096 + MIB - 1));
        assert_eq!(ranges[1].0, 4096 + MIB);
        assert_eq!(ranges.last().unwrap().1, 4096 + 16 * MIB - 1);

        // 值的末尾先到：最后一块截在 strlen - 1
        let short = bitpos_ranges(0, MIB + 10);
        assert_eq!(short, vec![(0, MIB - 1), (MIB, MIB + 9)]);

        // 起点已在末尾之后：一条都不发
        assert!(bitpos_ranges(50, 50).is_empty());
        assert!(bitpos_ranges(60, 50).is_empty());
    }

    /// field 是任意字节。拿界面上显示的那串十六进制去 `HGET` 永远取不到东西 ——
    /// 跟抽屉必须收 `RedisText` 而不是 `textOf()` 后的字符串是同一个道理，
    /// 这里是它在后端一侧的对应物。
    #[test]
    fn hash_field_locator_sends_the_raw_bytes_not_their_hex_rendering() {
        let target = ValueRef::HashField {
            key_base64: general_purpose::STANDARD.encode("cache:user:1"),
            // 1f 8b 08 —— gzip 的魔数，界面上显示成 "1f 8b 08"
            field_base64: "H4sI".into(),
        };
        let command = full_value_command(&target).expect("command should build");
        let packed = command.get_packed_command();

        assert!(contains_bytes(&packed, &[0x1f, 0x8b, 0x08]));
        assert!(!contains_bytes(&packed, b"1f 8b 08"));
    }

    #[test]
    fn a_broken_field_locator_fails_before_any_connection_is_borrowed() {
        let target = ValueRef::HashField {
            key_base64: general_purpose::STANDARD.encode("user:1"),
            field_base64: "not base64!!".into(),
        };
        assert!(full_value_command(&target).is_err());
    }

    /// `src/types/ipc.ts` 里的 `ValueRef` 是手抄的镜像，没有生成器 ——
    /// 线上的字段名抄错了只有这里能发现。
    #[test]
    fn value_ref_deserializes_the_camel_case_wire_shape() {
        let target: ValueRef =
            serde_json::from_str(r#"{"kind":"hashField","keyBase64":"aw==","fieldBase64":"YQ=="}"#)
                .expect("hashField should deserialize");
        assert!(matches!(
            target,
            ValueRef::HashField { field_base64, .. } if field_base64 == "YQ=="
        ));

        let target: ValueRef =
            serde_json::from_str(r#"{"kind":"listIndex","keyBase64":"aw==","index":-1}"#)
                .expect("listIndex should deserialize");
        assert!(matches!(target, ValueRef::ListIndex { index: -1, .. }));

        let target: ValueRef = serde_json::from_str(r#"{"kind":"string","keyBase64":"aw=="}"#)
            .expect("string should parse");
        assert!(matches!(target, ValueRef::String { .. }));

        let target: ValueRef = serde_json::from_str(
            r#"{"kind":"streamField","keyBase64":"aw==","id":"5-1","index":2,"fieldBase64":"YQ=="}"#,
        )
        .expect("streamField should deserialize");
        assert!(matches!(
            target,
            ValueRef::StreamField { id, index: 2, field_base64, .. } if id == "5-1" && field_base64 == "YQ=="
        ));

        let target: ValueRef = serde_json::from_str(
            r#"{"kind":"json","keyBase64":"aw==","path":[{"name":"YQ=="},{"index":3}]}"#,
        )
        .expect("json should deserialize");
        assert!(matches!(
            &target,
            ValueRef::Json { key_base64, path } if key_base64 == "aw==" && path == &[
                crate::services::json::JsonSegment::Name { name: "YQ==".into() },
                crate::services::json::JsonSegment::Index { index: 3 },
            ]
        ));
        // JSON 的完整值不走单条命令
        assert!(full_value_command(&target).is_err());
    }

    /// 区间端点必须是同一个完整 ID：`XRANGE k - +` 会取到别的条目。
    #[test]
    fn stream_field_locator_reads_exactly_one_entry() {
        let target = ValueRef::StreamField {
            key_base64: general_purpose::STANDARD.encode("events"),
            id: "1700000000000-3".into(),
            index: 1,
            field_base64: "H4sI".into(),
        };
        let command = full_value_command(&target).expect("command should build");
        let args = arg_bytes(&command);
        let expected: Vec<&[u8]> = vec![
            b"XRANGE",
            b"events",
            b"1700000000000-3",
            b"1700000000000-3",
            b"COUNT",
            b"1",
        ];
        assert_eq!(args, expected);

        for id in ["-", "+", "1700000000000", "(5-1", "a-b"] {
            let target = ValueRef::StreamField {
                key_base64: general_purpose::STANDARD.encode("events"),
                id: id.into(),
                index: 0,
                field_base64: "YQ==".into(),
            };
            assert!(
                full_value_command(&target).is_err(),
                "{id} should be refused"
            );
        }
        let broken = ValueRef::StreamField {
            key_base64: general_purpose::STANDARD.encode("events"),
            id: "5-1".into(),
            index: 0,
            field_base64: "not base64!!".into(),
        };
        assert!(full_value_command(&broken).is_err());
    }

    fn bulk(bytes: &[u8]) -> redis::Value {
        redis::Value::BulkString(bytes.to_vec())
    }

    fn xrange_reply(fields: &[&[u8]]) -> redis::Value {
        redis::Value::Array(vec![redis::Value::Array(vec![
            bulk(b"5-1"),
            redis::Value::Array(fields.iter().map(|field| bulk(field)).collect()),
        ])])
    }

    fn fault_code(result: AppResult<RedisText>) -> String {
        result.expect_err("should fail").payload().code
    }

    /// 字段重名时按下标取到的是**第二个**同名字段 —— 这就是定位符用下标不用字段名的原因。
    #[test]
    fn stream_field_takes_the_pair_at_its_index_even_with_duplicate_names() {
        let reply = xrange_reply(&[b"a", b"1", b"a", b"2"]);
        let text = stream_field_value(reply, 1, b"a").expect("second pair");
        assert_eq!(text.text.as_deref(), Some("2"));
        assert_eq!(text.total_bytes, None);
    }

    #[test]
    fn stream_field_never_turns_a_mismatch_into_an_empty_value() {
        assert_eq!(
            fault_code(stream_field_value(redis::Value::Array(Vec::new()), 0, b"a")),
            "redis.stream_entry_missing"
        );
        assert_eq!(
            fault_code(stream_field_value(xrange_reply(&[b"a", b"1"]), 0, b"b")),
            "redis.stream_field_mismatch"
        );
        // 这个位置上已经没有字段：与「名字不符」各有一句话
        assert_eq!(
            fault_code(stream_field_value(xrange_reply(&[b"a", b"1"]), 1, b"a")),
            "redis.stream_field_missing"
        );
        assert_eq!(
            fault_code(stream_field_value(
                xrange_reply(&[b"a", b"1"]),
                usize::MAX,
                b"a"
            )),
            "redis.stream_field_missing"
        );
    }

    /// 字段名按原始字节比较，不经过 UTF-8。
    #[test]
    fn stream_field_names_compare_as_raw_bytes() {
        let reply = xrange_reply(&[&[0x1f, 0x8b, 0x08], b"v"]);
        assert!(stream_field_value(reply.clone(), 0, &[0x1f, 0x8b, 0x08]).is_ok());
        assert!(stream_field_value(reply, 0, "\u{fffd}".as_bytes()).is_err());
    }

    /* ── Stream 写入 ──────────────────────────────────── */

    fn field(name: &[u8], value: &[u8]) -> StreamFieldInput {
        use base64::Engine;
        StreamFieldInput {
            field_base64: general_purpose::STANDARD.encode(name),
            value_base64: general_purpose::STANDARD.encode(value),
        }
    }

    fn write_fault(result: AppResult<redis::Cmd>) -> String {
        result.expect_err("should fail").payload().code
    }

    #[test]
    fn stream_ids_are_two_decimal_u64s() {
        assert_eq!(
            parse_stream_id("1700000000000-0"),
            Some((1_700_000_000_000, 0))
        );
        assert_eq!(
            parse_stream_id("18446744073709551615-18446744073709551615"),
            Some((u64::MAX, u64::MAX))
        );
        for id in [
            "",
            "*",
            "-",
            "+",
            "5",
            "5-",
            "-5",
            "5-*",
            "+5-1",
            "5-+1",
            " 5-1",
            "5-1 ",
            "5-1-2",
            "18446744073709551616-0",
        ] {
            assert_eq!(parse_stream_id(id), None, "{id:?}");
        }
    }

    fn arg_bytes(command: &redis::Cmd) -> Vec<Vec<u8>> {
        command
            .args_iter()
            .map(|arg| match arg {
                redis::Arg::Simple(bytes) => bytes.to_vec(),
                _ => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn xadd_keeps_duplicate_fields_in_order() {
        let command = build_xadd(b"events", "*", &[field(b"a", b"1"), field(b"a", b"2")])
            .expect("duplicates are legal");
        let expected: Vec<&[u8]> = vec![b"XADD", b"events", b"*", b"a", b"1", b"a", b"2"];
        assert_eq!(arg_bytes(&command), expected);
        assert!(build_xadd(b"events", "1700000000000-5", &[field(b"a", b"1")]).is_ok());
    }

    #[test]
    fn xadd_refuses_bad_ids_and_field_counts_before_any_connection() {
        let one = [field(b"a", b"1")];
        for id in ["", "5", "5-*", "abc", "-", "$"] {
            assert_eq!(
                write_fault(build_xadd(b"events", id, &one)),
                "redis.stream_invalid_id",
                "{id:?}"
            );
        }
        assert_eq!(
            write_fault(build_xadd(b"events", "*", &[])),
            "redis.stream_invalid_fields"
        );
        let too_many: Vec<_> = (0..=MAX_ROWS).map(|_| field(b"a", b"1")).collect();
        assert_eq!(
            write_fault(build_xadd(b"events", "*", &too_many)),
            "redis.stream_invalid_fields"
        );
        let half = vec![0u8; MAX_INITIAL_BYTES / 2];
        assert_eq!(
            write_fault(build_xadd(
                b"events",
                "*",
                &[field(b"a", &half), field(b"b", &half)]
            )),
            "redis.stream_too_large"
        );
    }

    fn command_failed(detail: &str) -> AppError {
        AppError::RedisCommandFailed(detail.into())
    }

    fn int_arg(payload: &crate::error::AppErrorPayload, name: &str) -> Option<i64> {
        match payload.args.get(name) {
            Some(crate::error::ErrorArg::Int(value)) => Some(*value),
            _ => None,
        }
    }

    /// 中途失败：原错误整个进 cause，不拼进 detail。
    fn assert_cause_is_the_timeout(payload: &crate::error::AppErrorPayload) {
        assert_eq!(payload.detail, None);
        let cause = payload
            .cause
            .as_ref()
            .expect("the original error is the cause");
        assert_eq!(cause.code, "redis.command_failed");
        assert_eq!(cause.detail.as_deref(), Some("timed out"));
    }

    /// 两条原文取自 Redis 7 / Redis 5 的真实回复。
    #[test]
    fn xadd_id_errors_are_translated_and_others_pass_through() {
        let too_small = translate_xadd_error(command_failed(
            "The ID specified in XADD is equal or smaller than the target stream top item- ERR",
        ))
        .payload();
        assert_eq!(too_small.code, "redis.stream_id_too_small");
        assert_eq!(too_small.detail, None, "英文原话不透出");

        let zero = translate_xadd_error(command_failed(
            "ERR The ID specified in XADD must be greater than 0-0",
        ))
        .payload();
        assert_eq!(zero.code, "redis.stream_id_zero");

        let wrong_type = translate_xadd_error(command_failed(
            "WRONGTYPE Operation against a key holding the wrong kind of value",
        ));
        assert!(matches!(wrong_type, AppError::RedisCommandFailed(_)));
        let denied = translate_xadd_error(AppError::PermissionDenied {
            command: Some("XADD".into()),
            detail: "NOPERM".into(),
        });
        assert!(matches!(denied, AppError::PermissionDenied { .. }));
    }

    fn ids(count: usize) -> Vec<String> {
        (0..count).map(|index| format!("{index}-0")).collect()
    }

    #[test]
    fn xdel_is_sent_in_chunks_of_a_thousand() {
        assert!(build_xdel_chunks(b"events", &[]).unwrap().is_empty());
        let chunks = build_xdel_chunks(b"events", &ids(2_500)).unwrap();
        let sizes: Vec<usize> = chunks
            .iter()
            .map(|command| command.args_iter().count() - 2)
            .collect();
        assert_eq!(sizes, vec![1_000, 1_000, 500]);
        // 每一块都是完整的 `XDEL key id…`，不是把 key 只放在第一块
        for command in &chunks {
            let mut args = command.args_iter();
            assert!(matches!(args.next(), Some(redis::Arg::Simple(b"XDEL"))));
            assert!(matches!(args.next(), Some(redis::Arg::Simple(b"events"))));
        }
        assert_eq!(
            build_xdel_chunks(b"events", &ids(10_000)).unwrap().len(),
            10
        );
    }

    #[test]
    fn xdel_refuses_partial_ids_and_oversized_batches() {
        assert_eq!(
            write_fault(build_xdel_chunks(b"events", &ids(10_001)).map(|_| redis::cmd("PING"))),
            "redis.stream_too_many_ids"
        );
        for bad in ["5", "*", "-", "+", "5-x", ""] {
            let mut batch = ids(3);
            batch.push(bad.into());
            assert_eq!(
                write_fault(build_xdel_chunks(b"events", &batch).map(|_| redis::cmd("PING"))),
                "redis.stream_invalid_id",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_failure_after_some_chunks_reports_what_was_confirmed() {
        let payload = partial_delete_fault(1_000, command_failed("timed out")).payload();
        assert_eq!(payload.code, "redis.stream_delete_partial");
        assert_eq!(int_arg(&payload, "deleted"), Some(1_000));
        assert_cause_is_the_timeout(&payload);
    }

    #[test]
    fn duplicate_ids_are_dropped_keeping_the_first_occurrence_order() {
        let list = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let ids = list(&["3-1", "1-1", "3-1", "2-1", "1-1"]);
        assert_eq!(unique_ids(&ids), list(&["3-1", "1-1", "2-1"]));
        assert!(unique_ids(&[]).is_empty());
    }

    #[test]
    fn xack_is_chunked_like_xdel_with_the_group_as_raw_bytes() {
        assert!(build_xack_chunks(b"events", b"g", &[]).unwrap().is_empty());
        let chunks = build_xack_chunks(b"events", &[0xff, 0x00], &ids(2_500)).unwrap();
        let sizes: Vec<usize> = chunks
            .iter()
            .map(|command| command.args_iter().count() - 3)
            .collect();
        assert_eq!(sizes, vec![1_000, 1_000, 500]);
        for command in &chunks {
            let args = arg_bytes(command);
            assert_eq!(
                args[..3],
                [b"XACK".to_vec(), b"events".to_vec(), vec![0xff, 0x00]]
            );
        }
        assert_eq!(
            write_fault(
                build_xack_chunks(b"events", b"g", &ids(10_001)).map(|_| redis::cmd("PING"))
            ),
            "redis.stream_too_many_ids"
        );
        let mut batch = ids(2);
        batch.push("5".into());
        assert_eq!(
            write_fault(build_xack_chunks(b"events", b"g", &batch).map(|_| redis::cmd("PING"))),
            "redis.stream_invalid_id"
        );
    }

    #[test]
    fn xclaim_puts_justid_at_the_end_of_every_chunk() {
        let chunks =
            build_xclaim_chunks(b"events", b"g", &[0x1f, 0x8b], 60_000, &ids(1_001)).unwrap();
        assert_eq!(chunks.len(), 2);
        for (command, count) in chunks.iter().zip([1_000, 1]) {
            let args = arg_bytes(command);
            assert_eq!(
                args[..5],
                [
                    b"XCLAIM".to_vec(),
                    b"events".to_vec(),
                    b"g".to_vec(),
                    vec![0x1f, 0x8b],
                    b"60000".to_vec()
                ]
            );
            // JUSTID 写在 ID 之后：不递增投递次数，见 build_xclaim_chunks
            assert_eq!(args.last().unwrap(), b"JUSTID");
            assert_eq!(args.len(), 5 + count + 1);
        }
        assert_eq!(arg_bytes(&chunks[1])[5], b"1000-0");
    }

    #[test]
    fn xclaim_refuses_an_empty_consumer_and_bad_ids() {
        assert_eq!(
            write_fault(
                build_xclaim_chunks(b"events", b"g", b"", 0, &ids(1)).map(|_| redis::cmd("PING"))
            ),
            "redis.stream_invalid_consumer"
        );
        assert_eq!(
            write_fault(
                build_xclaim_chunks(b"events", b"g", b"c", 0, &ids(10_001))
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_too_many_ids"
        );
        assert_eq!(
            write_fault(
                build_xclaim_chunks(b"events", b"g", b"c", 0, &["*".to_string()])
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_invalid_id"
        );
    }

    #[test]
    fn claimed_ids_are_read_in_order_and_a_malformed_reply_is_an_error() {
        let mut claimed = vec!["1-1".to_string()];
        absorb_claimed(
            &mut claimed,
            redis::Value::Array(vec![
                redis::Value::BulkString(b"2-1".to_vec()),
                redis::Value::BulkString(b"3-1".to_vec()),
            ]),
        )
        .unwrap();
        assert_eq!(claimed, ["1-1", "2-1", "3-1"]);
        absorb_claimed(&mut claimed, redis::Value::Array(Vec::new())).unwrap();
        absorb_claimed(&mut claimed, redis::Value::Nil).unwrap();
        assert_eq!(claimed.len(), 3);
        assert!(absorb_claimed(&mut claimed, redis::Value::Int(1)).is_err());
        assert!(absorb_claimed(
            &mut claimed,
            redis::Value::Array(vec![redis::Value::Array(Vec::new())])
        )
        .is_err());
    }

    #[test]
    fn ack_and_claim_failures_after_some_chunks_report_what_was_confirmed() {
        let ack = partial_ack_fault(1_000, command_failed("timed out")).payload();
        assert_eq!(ack.code, "redis.stream_ack_partial");
        assert_eq!(int_arg(&ack, "acked"), Some(1_000));
        assert_cause_is_the_timeout(&ack);

        let claim = partial_claim_fault(7, command_failed("timed out")).payload();
        assert_eq!(claim.code, "redis.stream_claim_partial");
        assert_eq!(int_arg(&claim, "claimed"), Some(7));
    }

    #[test]
    fn a_vanished_group_on_claim_is_translated() {
        let error = translate_group_error(command_failed(
            "NOGROUP No such key 'events' or consumer group 'nope'",
        ));
        assert_eq!(error.payload().code, "redis.stream_no_group");
    }

    /* ── 恢复与清理（XAUTOCLAIM、XNACK） ──────────────── */

    #[test]
    fn xautoclaim_sends_count_and_justid_after_the_start() {
        let command = build_xautoclaim(b"events", &[0xff, b'g'], &[0x1f, 0x8b], 60_000, "0-0", 37);
        assert_eq!(
            arg_bytes(&command),
            [
                b"XAUTOCLAIM".to_vec(),
                b"events".to_vec(),
                vec![0xff, b'g'],
                vec![0x1f, 0x8b],
                b"60000".to_vec(),
                b"0-0".to_vec(),
                b"COUNT".to_vec(),
                b"37".to_vec(),
                b"JUSTID".to_vec()
            ]
        );
    }

    #[test]
    fn xautoclaim_refuses_an_empty_consumer_a_partial_start_and_a_bad_limit() {
        assert!(check_autoclaim(b"c", "0-0", 1).is_ok());
        assert!(check_autoclaim(b"c", "1700000000000-5", MAX_AUTOCLAIM_LIMIT).is_ok());
        let code = |result: AppResult<()>| result.expect_err("should fail").payload().code;
        assert_eq!(
            code(check_autoclaim(b"", "0-0", 10)),
            "redis.stream_invalid_consumer"
        );
        for bad in ["", "0", "-", "+", "(1-1", "1-", "abc"] {
            assert_eq!(
                code(check_autoclaim(b"c", bad, 10)),
                "redis.stream_invalid_id",
                "{bad:?}"
            );
        }
        for bad in [0, MAX_AUTOCLAIM_LIMIT + 1] {
            assert_eq!(
                code(check_autoclaim(b"c", "0-0", bad)),
                "redis.stream_invalid_count",
                "{bad}"
            );
        }
    }

    /// 7.0+ 三格（第三格是被清掉的悬空引用），6.2 两格；`JUSTID` 下第二格是一串 ID。
    #[test]
    fn xautoclaim_replies_have_two_or_three_parts() {
        let ids = |items: &[&[u8]]| redis::Value::Array(items.iter().map(|id| bulk(id)).collect());
        assert_eq!(
            parse_xautoclaim(redis::Value::Array(vec![
                bulk(b"3-1"),
                ids(&[b"1-1"]),
                ids(&[b"2-1"]),
            ]))
            .unwrap(),
            AutoclaimRound {
                next: "3-1".into(),
                claimed: vec!["1-1".into()],
                deleted: vec!["2-1".into()],
            }
        );
        assert_eq!(
            parse_xautoclaim(redis::Value::Array(vec![
                bulk(b"0-0"),
                ids(&[b"1-1", b"2-1"]),
            ]))
            .unwrap(),
            AutoclaimRound {
                next: "0-0".into(),
                claimed: vec!["1-1".into(), "2-1".into()],
                deleted: Vec::new(),
            }
        );
        // RESP3 下游标是 simple string 也认
        let simple = parse_xautoclaim(redis::Value::Array(vec![
            redis::Value::SimpleString("0-0".into()),
            ids(&[]),
            ids(&[]),
        ]))
        .unwrap();
        assert_eq!(simple.next, "0-0");

        for bad in [
            redis::Value::Nil,
            redis::Value::Array(vec![bulk(b"0-0")]),
            redis::Value::Array(vec![bulk(b"0-0"), ids(&[]), ids(&[]), ids(&[])]),
            redis::Value::Array(vec![redis::Value::Nil, ids(&[])]),
            // 不带 JUSTID 时第二格是整条消息，这里不该出现
            redis::Value::Array(vec![
                bulk(b"0-0"),
                redis::Value::Array(vec![redis::Value::Array(vec![bulk(b"1-1")])]),
            ]),
        ] {
            assert!(parse_xautoclaim(bad.clone()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_autoclaim_failure_after_some_rounds_reports_what_was_claimed() {
        let done = StreamAutoclaimResult {
            claimed: vec!["1-1".into(), "2-1".into()],
            deleted: vec!["3-1".into()],
            next: "4-1".into(),
        };
        let payload = partial_autoclaim_fault(&done, command_failed("timed out")).payload();
        assert_eq!(payload.code, "redis.stream_autoclaim_partial");
        assert_eq!(int_arg(&payload, "claimed"), Some(2));
        assert_eq!(int_arg(&payload, "cleaned"), Some(1));
        assert_cause_is_the_timeout(&payload);
    }

    #[test]
    fn xnack_writes_mode_then_ids_numids_in_every_chunk() {
        assert!(
            build_xnack_chunks(b"events", b"g", StreamNackMode::Fail, &[])
                .unwrap()
                .is_empty()
        );
        let chunks =
            build_xnack_chunks(b"events", &[0xff, b'g'], StreamNackMode::Fatal, &ids(1_001))
                .unwrap();
        assert_eq!(chunks.len(), 2);
        for (command, count) in chunks.iter().zip([1_000usize, 1]) {
            let args = arg_bytes(command);
            assert_eq!(
                args[..6],
                [
                    b"XNACK".to_vec(),
                    b"events".to_vec(),
                    vec![0xff, b'g'],
                    b"FATAL".to_vec(),
                    b"IDS".to_vec(),
                    count.to_string().into_bytes()
                ]
            );
            // 不带 RETRYCOUNT / FORCE：ID 之后什么都没有
            assert_eq!(args.len(), 6 + count);
        }
        assert_eq!(arg_bytes(&chunks[1])[6], b"1000-0");
        for (mode, token) in [
            (StreamNackMode::Silent, "SILENT"),
            (StreamNackMode::Fail, "FAIL"),
        ] {
            let command = &build_xnack_chunks(b"events", b"g", mode, &ids(1)).unwrap()[0];
            assert_eq!(arg_bytes(command)[3], token.as_bytes());
        }
        assert_eq!(
            write_fault(
                build_xnack_chunks(b"events", b"g", StreamNackMode::Silent, &ids(10_001))
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_too_many_ids"
        );
        assert_eq!(
            write_fault(
                build_xnack_chunks(b"events", b"g", StreamNackMode::Silent, &["5".to_string()])
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_invalid_id"
        );
    }

    #[test]
    fn nack_mode_deserializes_the_lowercase_wire_shape() {
        for (wire, mode) in [
            (r#""silent""#, StreamNackMode::Silent),
            (r#""fail""#, StreamNackMode::Fail),
            (r#""fatal""#, StreamNackMode::Fatal),
        ] {
            assert_eq!(serde_json::from_str::<StreamNackMode>(wire).unwrap(), mode);
        }
        assert!(serde_json::from_str::<StreamNackMode>(r#""FATAL""#).is_err());
        let payload = partial_nack_fault(3, command_failed("timed out")).payload();
        assert_eq!(payload.code, "redis.stream_nack_partial");
        assert_eq!(int_arg(&payload, "released"), Some(3));
    }

    /// 第一块超时：说出「可能已经释放」；不是中途失败（一条都没确认），原错误进 cause。
    #[test]
    fn an_unknown_first_nack_says_it_may_have_released() {
        let payload = unknown_nack_fault(command_failed("timed out")).payload();
        assert_eq!(payload.code, "redis.stream_nack_outcome_unknown");
        assert!(!payload.code.ends_with("_partial"));
        assert_cause_is_the_timeout(&payload);
    }

    #[test]
    fn only_io_and_timeouts_leave_the_outcome_unknown() {
        let timeout = redis::RedisError::from(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "timed out",
        ));
        assert!(outcome_unknown(&timeout));
        let dropped = redis::RedisError::from(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "reset",
        ));
        assert!(outcome_unknown(&dropped));
        let refused = redis::RedisError::from((redis::ErrorKind::Client, "client side"));
        assert!(!outcome_unknown(&refused));
    }

    #[test]
    fn trim_strategy_deserializes_the_camel_case_wire_shape() {
        let strategy: StreamTrimStrategy = serde_json::from_str(r#""maxLen""#).unwrap();
        assert_eq!(strategy, StreamTrimStrategy::MaxLen);
        let strategy: StreamTrimStrategy = serde_json::from_str(r#""minId""#).unwrap();
        assert_eq!(strategy, StreamTrimStrategy::MinId);
        assert!(serde_json::from_str::<StreamTrimStrategy>(r#""MAXLEN""#).is_err());
    }

    fn trim_args(strategy: StreamTrimStrategy, threshold: &str, approximate: bool) -> Vec<String> {
        trim_args_with(strategy, threshold, approximate, None)
    }

    fn trim_args_with(
        strategy: StreamTrimStrategy,
        threshold: &str,
        approximate: bool,
        policy: Option<StreamRefPolicy>,
    ) -> Vec<String> {
        let command = build_xtrim(b"events", strategy, threshold, approximate, policy)
            .expect("command should build");
        arg_bytes(&command)
            .into_iter()
            .map(|bytes| String::from_utf8(bytes).unwrap())
            .collect()
    }

    /// 精确模式不写 `=`：Redis 5 / 6.0 的 `MAXLEN = N` 是语法错误。
    #[test]
    fn xtrim_writes_tilde_only_when_approximate() {
        assert_eq!(
            trim_args(StreamTrimStrategy::MaxLen, "100", false),
            ["XTRIM", "events", "MAXLEN", "100"]
        );
        assert_eq!(
            trim_args(StreamTrimStrategy::MaxLen, "0", true),
            ["XTRIM", "events", "MAXLEN", "~", "0"]
        );
        assert_eq!(
            trim_args(StreamTrimStrategy::MinId, "1700000000000-5", false),
            ["XTRIM", "events", "MINID", "1700000000000-5"]
        );
        assert_eq!(
            trim_args(StreamTrimStrategy::MinId, "1700000000000", true),
            ["XTRIM", "events", "MINID", "~", "1700000000000"]
        );
    }

    /// 策略写在阈值之后（实测写在前面服务端把它当成阈值）；不给就不写，老服务端照常能裁。
    #[test]
    fn xtrim_writes_the_ref_policy_after_the_threshold() {
        assert_eq!(
            trim_args_with(
                StreamTrimStrategy::MaxLen,
                "100",
                false,
                Some(StreamRefPolicy::Acked)
            ),
            ["XTRIM", "events", "MAXLEN", "100", "ACKED"]
        );
        assert_eq!(
            trim_args_with(
                StreamTrimStrategy::MinId,
                "5-1",
                true,
                Some(StreamRefPolicy::DelRef)
            ),
            ["XTRIM", "events", "MINID", "~", "5-1", "DELREF"]
        );
        assert_eq!(
            trim_args_with(
                StreamTrimStrategy::MaxLen,
                "0",
                false,
                Some(StreamRefPolicy::KeepRef)
            ),
            ["XTRIM", "events", "MAXLEN", "0", "KEEPREF"]
        );
    }

    #[test]
    fn ref_policy_deserializes_the_camel_case_wire_shape() {
        for (wire, policy) in [
            (r#""keepRef""#, StreamRefPolicy::KeepRef),
            (r#""delRef""#, StreamRefPolicy::DelRef),
            (r#""acked""#, StreamRefPolicy::Acked),
        ] {
            assert_eq!(
                serde_json::from_str::<StreamRefPolicy>(wire).unwrap(),
                policy
            );
        }
        assert!(serde_json::from_str::<StreamRefPolicy>(r#""KEEPREF""#).is_err());
        assert_eq!(
            serde_json::to_string(&[
                StreamDeleteOutcome::Deleted,
                StreamDeleteOutcome::Missing,
                StreamDeleteOutcome::Referenced
            ])
            .unwrap(),
            r#"["deleted","missing","referenced"]"#
        );
    }

    #[test]
    fn xackdel_and_xdelex_write_policy_then_ids_numids_in_every_chunk() {
        assert!(
            build_xackdel_chunks(b"events", b"g", StreamRefPolicy::KeepRef, &[])
                .unwrap()
                .is_empty()
        );
        let chunks = build_xackdel_chunks(
            b"events",
            &[0xff, b'g'],
            StreamRefPolicy::Acked,
            &ids(1_001),
        )
        .unwrap();
        assert_eq!(chunks.len(), 2);
        for (command, count) in chunks.iter().zip([1_000usize, 1]) {
            let args = arg_bytes(command);
            assert_eq!(
                args[..6],
                [
                    b"XACKDEL".to_vec(),
                    b"events".to_vec(),
                    vec![0xff, b'g'],
                    b"ACKED".to_vec(),
                    b"IDS".to_vec(),
                    count.to_string().into_bytes()
                ]
            );
            assert_eq!(args.len(), 6 + count);
        }
        assert_eq!(arg_bytes(&chunks[1])[6], b"1000-0");

        let chunks = build_xdelex_chunks(b"events", StreamRefPolicy::DelRef, &ids(1_001)).unwrap();
        assert_eq!(chunks.len(), 2);
        for (command, count) in chunks.iter().zip([1_000usize, 1]) {
            let args = arg_bytes(command);
            assert_eq!(
                args[..5],
                [
                    b"XDELEX".to_vec(),
                    b"events".to_vec(),
                    b"DELREF".to_vec(),
                    b"IDS".to_vec(),
                    count.to_string().into_bytes()
                ]
            );
            assert_eq!(args.len(), 5 + count);
        }
        let keep = &build_xdelex_chunks(b"events", StreamRefPolicy::KeepRef, &ids(1)).unwrap()[0];
        assert_eq!(arg_bytes(keep)[2], b"KEEPREF");

        for result in [
            build_xackdel_chunks(b"events", b"g", StreamRefPolicy::KeepRef, &ids(10_001)),
            build_xdelex_chunks(b"events", StreamRefPolicy::KeepRef, &ids(10_001)),
        ] {
            assert_eq!(
                write_fault(result.map(|_| redis::cmd("PING"))),
                "redis.stream_too_many_ids"
            );
        }
        assert_eq!(
            write_fault(
                build_xdelex_chunks(b"events", StreamRefPolicy::KeepRef, &["5".to_string()])
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_invalid_id"
        );
    }

    /// 按码值译，不按位置；格数不符、认不出的码整块报错，已并进的不动。
    #[test]
    fn delete_outcomes_are_translated_by_code_value() {
        let codes = |values: &[i64]| {
            redis::Value::Array(values.iter().map(|code| redis::Value::Int(*code)).collect())
        };
        let mut outcomes = Vec::new();
        absorb_outcomes(&mut outcomes, codes(&[2, -1, 1]), 3, "XDELEX").unwrap();
        assert_eq!(
            outcomes,
            [
                StreamDeleteOutcome::Referenced,
                StreamDeleteOutcome::Missing,
                StreamDeleteOutcome::Deleted
            ]
        );

        let mut outcomes = Vec::new();
        for bad in [
            codes(&[1, 0]),
            codes(&[1, 3]),
            codes(&[1]),
            codes(&[1, 1, 1]),
        ] {
            let error = absorb_outcomes(&mut outcomes, bad, 2, "XACKDEL").unwrap_err();
            assert!(
                matches!(error, AppError::RedisCommandFailed(_)),
                "{error:?}"
            );
            assert!(outcomes.is_empty());
        }
        assert!(absorb_outcomes(&mut outcomes, redis::Value::Int(1), 1, "XDELEX").is_err());

        // 第二块的格数是余量：1001 个 ID 的第二块只有 1 格
        let mut outcomes = vec![StreamDeleteOutcome::Deleted; STREAM_ID_CHUNK];
        absorb_outcomes(&mut outcomes, codes(&[-1]), STREAM_ID_CHUNK + 1, "XDELEX").unwrap();
        assert_eq!(outcomes.last(), Some(&StreamDeleteOutcome::Missing));
        assert!(
            absorb_outcomes(&mut outcomes, codes(&[1]), STREAM_ID_CHUNK + 1, "XDELEX").is_err()
        );
    }

    #[test]
    fn a_ref_delete_failure_after_some_chunks_reports_what_was_done() {
        let done = [
            StreamDeleteOutcome::Deleted,
            StreamDeleteOutcome::Referenced,
            StreamDeleteOutcome::Deleted,
        ];
        let payload = partial_outcomes_fault(
            ErrorCode::StreamAckDeletePartial,
            &done,
            command_failed("timed out"),
        )
        .payload();
        assert_eq!(payload.code, "redis.stream_ack_delete_partial");
        assert_eq!(int_arg(&payload, "processed"), Some(3));
        assert_eq!(int_arg(&payload, "deleted"), Some(2));
        assert_cause_is_the_timeout(&payload);
    }

    #[test]
    fn xtrim_refuses_thresholds_of_the_wrong_shape() {
        for (strategy, threshold) in [
            (StreamTrimStrategy::MaxLen, "-1"),
            (StreamTrimStrategy::MaxLen, "1.5"),
            (StreamTrimStrategy::MaxLen, ""),
            (StreamTrimStrategy::MaxLen, "5-1"),
            (StreamTrimStrategy::MaxLen, "18446744073709551616"),
            (StreamTrimStrategy::MinId, ""),
            (StreamTrimStrategy::MinId, "*"),
            (StreamTrimStrategy::MinId, "5-"),
            (StreamTrimStrategy::MinId, "abc"),
        ] {
            assert_eq!(
                write_fault(build_xtrim(b"events", strategy, threshold, false, None)),
                "redis.stream_invalid_threshold",
                "{strategy:?} {threshold:?}"
            );
        }
    }

    /// Set / ZSet 没有变体，而且补不出来：成员既是值又是定位符。
    /// 谁想"补齐"这一格，先看 `doc/backend/ipc-contract.md`「完整值重取」。
    #[test]
    fn there_is_no_locator_for_a_collection_member() {
        assert!(
            serde_json::from_str::<ValueRef>(r#"{"kind":"setMember","keyBase64":"aw=="}"#).is_err()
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

    /* ── Stream 消费组（只读） ────────────────────────── */

    fn int(value: i64) -> redis::Value {
        redis::Value::Int(value)
    }

    fn info_row(pairs: Vec<(&str, redis::Value)>) -> redis::Value {
        redis::Value::Array(
            pairs
                .into_iter()
                .flat_map(|(name, value)| [bulk(name.as_bytes()), value])
                .collect(),
        )
    }

    /// Redis 5 只有四个字段，7.0 加 `entries-read` / `lag`（`lag` 可以是 nil），新版本还会再加。
    #[test]
    fn xinfo_groups_fill_entries_read_and_lag_only_when_the_reply_has_them() {
        let reply = redis::Value::Array(vec![
            info_row(vec![
                ("name", bulk(b"old")),
                ("consumers", int(2)),
                ("pending", int(5)),
                ("last-delivered-id", bulk(b"7-1")),
            ]),
            info_row(vec![
                ("name", bulk(b"new")),
                ("consumers", int(0)),
                ("pending", int(0)),
                ("last-delivered-id", bulk(b"0-0")),
                ("entries-read", int(3)),
                ("lag", redis::Value::Nil),
                ("some-future-field", bulk(b"x")),
            ]),
            info_row(vec![
                ("lag", int(4)),
                ("entries-read", redis::Value::Nil),
                ("name", bulk(&[0xff, 0x00])),
            ]),
        ]);
        let groups = parse_xinfo_groups(reply);
        assert_eq!(groups.len(), 3);

        assert_eq!(groups[0].name.text.as_deref(), Some("old"));
        assert_eq!((groups[0].consumers, groups[0].pending), (2, 5));
        assert_eq!(groups[0].last_delivered_id, "7-1");
        assert_eq!((groups[0].entries_read, groups[0].lag), (None, None));

        assert_eq!((groups[1].entries_read, groups[1].lag), (Some(3), None));
        assert_eq!((groups[2].entries_read, groups[2].lag), (None, Some(4)));
        // 组名是字节：非 UTF-8 走 base64，不截断
        assert_eq!(groups[2].name.text, None);
        assert_eq!(groups[2].name.base64.as_deref(), Some("/wA="));
        assert_eq!(groups[2].name.total_bytes, None);
    }

    #[test]
    fn xinfo_reads_resp3_maps_like_flat_pairs() {
        let reply = redis::Value::Array(vec![redis::Value::Map(vec![
            (bulk(b"name"), bulk(b"g")),
            (bulk(b"pending"), int(1)),
            (bulk(b"lag"), int(0)),
        ])]);
        let groups = parse_xinfo_groups(reply);
        assert_eq!(groups[0].name.text.as_deref(), Some("g"));
        assert_eq!((groups[0].pending, groups[0].lag), (1, Some(0)));
    }

    /// 某个字段的值恰好是 2 元素数组时，后面的字段不能错位（不按 RESP3 的成对数组拆）。
    #[test]
    fn xinfo_rows_with_an_array_value_stay_aligned() {
        let reply = redis::Value::Array(vec![info_row(vec![
            ("name", bulk(b"g")),
            (
                "some-future-field",
                redis::Value::Array(vec![bulk(b"a"), bulk(b"b")]),
            ),
            ("consumers", int(2)),
            ("pending", int(7)),
            ("last-delivered-id", bulk(b"9-1")),
        ])]);
        let groups = parse_xinfo_groups(reply);
        assert_eq!(groups[0].name.text.as_deref(), Some("g"));
        assert_eq!((groups[0].consumers, groups[0].pending), (2, 7));
        assert_eq!(groups[0].last_delivered_id, "9-1");

        let reply = redis::Value::Array(vec![info_row(vec![
            ("idle", redis::Value::Array(vec![int(1), int(2)])),
            ("name", bulk(b"alice")),
            ("pending", int(3)),
        ])]);
        let consumers = parse_xinfo_consumers(reply);
        assert_eq!(consumers[0].name.text.as_deref(), Some("alice"));
        assert_eq!(consumers[0].pending, 3);
    }

    /// 7.2 加了 `inactive`，-1 是「从未成功交互」，原样给出。
    #[test]
    fn xinfo_consumers_fill_inactive_only_when_the_reply_has_it() {
        let reply = redis::Value::Array(vec![
            info_row(vec![
                ("name", bulk(b"alice")),
                ("pending", int(2)),
                ("idle", int(1500)),
            ]),
            info_row(vec![
                ("name", bulk(&[0x1f, 0x8b])),
                ("pending", int(0)),
                ("idle", int(10)),
                ("inactive", int(-1)),
                ("some-future-field", int(9)),
            ]),
        ]);
        let consumers = parse_xinfo_consumers(reply);
        assert_eq!(consumers.len(), 2);
        assert_eq!(consumers[0].name.text.as_deref(), Some("alice"));
        assert_eq!((consumers[0].pending, consumers[0].idle_ms), (2, 1500));
        assert_eq!(consumers[0].inactive_ms, None);
        assert_eq!(consumers[1].name.base64.as_deref(), Some("H4s="));
        assert_eq!(consumers[1].inactive_ms, Some(-1));
    }

    #[test]
    fn an_empty_pel_summary_has_no_ids_and_no_consumers() {
        let reply = redis::Value::Array(vec![
            int(0),
            redis::Value::Nil,
            redis::Value::Nil,
            redis::Value::Nil,
        ]);
        let summary = parse_xpending_summary(reply).unwrap();
        assert_eq!(summary.count, 0);
        assert_eq!((summary.min_id, summary.max_id), (None, None));
        assert!(summary.consumers.is_empty());
    }

    /// 每个消费者的条数在 RESP2 下是 bulk string，不是整数。
    #[test]
    fn a_pel_summary_lists_each_holder_with_its_count() {
        let reply = redis::Value::Array(vec![
            int(3),
            bulk(b"1-1"),
            bulk(b"3-1"),
            redis::Value::Array(vec![
                redis::Value::Array(vec![bulk(b"alice"), bulk(b"2")]),
                redis::Value::Array(vec![bulk(&[0xff]), int(1)]),
            ]),
        ]);
        let summary = parse_xpending_summary(reply).unwrap();
        assert_eq!(summary.count, 3);
        assert_eq!(summary.min_id.as_deref(), Some("1-1"));
        assert_eq!(summary.max_id.as_deref(), Some("3-1"));
        assert_eq!(summary.consumers.len(), 2);
        assert_eq!(summary.consumers[0].name.text.as_deref(), Some("alice"));
        assert_eq!(summary.consumers[0].count, 2);
        assert_eq!(summary.consumers[1].name.base64.as_deref(), Some("/w=="));
        assert_eq!(summary.consumers[1].count, 1);

        assert!(parse_xpending_summary(redis::Value::Nil).is_err());
        assert!(parse_xpending_summary(redis::Value::Array(vec![int(0)])).is_err());
    }

    #[test]
    fn pel_entries_parse_and_a_malformed_row_is_an_error_not_a_gap() {
        let reply = redis::Value::Array(vec![
            redis::Value::Array(vec![bulk(b"1-1"), bulk(b"alice"), int(9000), int(2)]),
            redis::Value::Array(vec![bulk(b"2-1"), bulk(&[0xff]), int(5), int(i64::MAX)]),
        ]);
        let entries = parse_xpending_entries(reply).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "1-1");
        assert_eq!(entries[0].consumer.text.as_deref(), Some("alice"));
        assert_eq!((entries[0].idle_ms, entries[0].deliveries), (9000, 2));
        assert_eq!(entries[1].consumer.base64.as_deref(), Some("/w=="));
        // XNACK FATAL 的标记
        assert_eq!(entries[1].deliveries, i64::MAX as u64);

        assert!(parse_xpending_entries(redis::Value::Array(Vec::new()))
            .unwrap()
            .is_empty());
        let short = redis::Value::Array(vec![redis::Value::Array(vec![bulk(b"1-1"), bulk(b"a")])]);
        assert!(parse_xpending_entries(short).is_err());
        assert!(parse_xpending_entries(int(1)).is_err());
    }

    fn xpending_args(start: &str, end: &str, consumer: Option<&[u8]>) -> Vec<Vec<u8>> {
        let command =
            build_xpending(b"events", b"g", start, end, 10, consumer).expect("range is not empty");
        arg_bytes(&command)
    }

    fn strings(args: &[&str]) -> Vec<Vec<u8>> {
        args.iter().map(|arg| arg.as_bytes().to_vec()).collect()
    }

    /// 从不发 `IDLE`（闲置在后端筛）；消费者在最后，名字按原始字节发。
    #[test]
    fn xpending_never_sends_idle_and_puts_the_consumer_last() {
        assert_eq!(
            xpending_args("-", "+", None),
            strings(&["XPENDING", "events", "g", "-", "+", "10"])
        );
        let mut expected = strings(&["XPENDING", "events", "g", "-", "+", "10"]);
        expected.push(vec![0xff, 0x00]);
        assert_eq!(xpending_args("-", "+", Some(&[0xff, 0x00])), expected);
    }

    /// 续页的 `(` 换成相邻 ID：5.x / 6.0 不认开区间。
    #[test]
    fn xpending_turns_exclusive_bounds_into_adjacent_ids() {
        assert_eq!(
            xpending_args("(5-3", "+", Some(b"c")),
            strings(&["XPENDING", "events", "g", "5-4", "+", "10", "c"])
        );
        assert_eq!(
            xpending_args("-", "(5-0", None),
            strings(&[
                "XPENDING",
                "events",
                "g",
                "-",
                "4-18446744073709551615",
                "10"
            ])
        );
        // 区间必然为空：不发命令
        assert!(build_xpending(b"events", b"g", "-", "(0-0", 10, None).is_none());
    }

    #[test]
    fn xpending_count_must_be_within_one_page() {
        for count in [0, MAX_STREAM_PENDING_COUNT + 1] {
            let error = check_pending_count(count).expect_err("count out of range");
            assert_eq!(
                error.payload().code,
                "redis.stream_invalid_count",
                "{count}"
            );
        }
        assert!(check_pending_count(MAX_STREAM_PENDING_COUNT).is_ok());
    }

    /// 被释放的条目（闲置 -1）满足任何阈值，与服务端 `XPENDING … IDLE` 一致。
    #[test]
    fn released_entries_pass_any_idle_threshold() {
        let entry = |idle_ms: i64| StreamPendingEntry {
            id: "1-1".into(),
            consumer: RedisText::default(),
            idle_ms,
            deliveries: 1,
        };
        assert!(idle_at_least(&entry(1_000), 1_000));
        assert!(!idle_at_least(&entry(999), 1_000));
        assert!(idle_at_least(&entry(-1), u64::MAX));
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

    #[test]
    fn vanished_groups_and_keys_are_translated() {
        let code = |detail: &str| {
            translate_group_error(AppError::RedisCommandFailed(detail.into()))
                .payload()
                .code
        };
        assert_eq!(
            code("NOGROUP: No such key 'k' or consumer group 'g'"),
            "redis.stream_no_group"
        );
        assert_eq!(
            code("An error was signalled by the server - ResponseError: no such key"),
            "redis.stream_key_missing"
        );
        assert_eq!(
            code("WRONGTYPE Operation against a key"),
            "redis.command_failed"
        );
    }

    /* ── 组管理 ───────────────────────────────────────── */

    /// 原文取自 Redis 5 / 6 / 7 / 8 与 Valkey 8 的真实回复（各版本一致），redis-rs 把错误码挪到了末尾。
    #[test]
    fn xgroup_errors_are_translated() {
        let code = |detail: &str| translate_group_error(command_failed(detail)).payload().code;
        assert_eq!(
            code("Consumer Group name already exists- BUSYGROUP"),
            "redis.stream_group_exists"
        );
        assert_eq!(
            code("The XGROUP subcommand requires the key to exist. Note that for CREATE you may want to use the MKSTREAM option to create an empty stream automatically.- ERR"),
            "redis.stream_key_missing"
        );
        assert_eq!(
            code("No such consumer group 'nope' for key name 'events'- NOGROUP"),
            "redis.stream_no_group"
        );
        // 格式类在拼命令时就拒绝，走到服务端的这一句不认
        assert_eq!(
            code("Invalid stream ID specified as stream command argument- ERR"),
            "redis.command_failed"
        );
    }

    #[test]
    fn group_positions_are_dollar_zero_or_a_full_id() {
        for ok in ["$", "0", "0-0", "1700000000000-5"] {
            assert!(check_group_position(ok).is_ok(), "{ok}");
        }
        // 只写毫秒服务端也收（按 <ms>-0），界面不用这种形态
        for bad in [
            "", "5", "-", "+", ">", "*", "1-", "-1", "1-2-3", "+1-0", " 1-0", "00", "abc",
        ] {
            let error = check_group_position(bad).expect_err(bad);
            assert_eq!(error.payload().code, "redis.stream_invalid_id", "{bad:?}");
        }
    }

    #[test]
    fn xgroup_create_sends_no_mkstream_and_refuses_an_empty_name() {
        let command = build_xgroup_create(b"events", &[0xff, b'g'], "$").unwrap();
        assert_eq!(
            arg_bytes(&command),
            [
                b"XGROUP".to_vec(),
                b"CREATE".to_vec(),
                b"events".to_vec(),
                vec![0xff, b'g'],
                b"$".to_vec()
            ]
        );
        let empty = build_xgroup_create(b"events", b"", "0").expect_err("empty name");
        assert_eq!(empty.payload().code, "redis.stream_invalid_group");
        let bad = build_xgroup_create(b"events", b"g", "5").expect_err("bare ms");
        assert_eq!(bad.payload().code, "redis.stream_invalid_id");
    }

    /// SETID 不带 `ENTRIESREAD`；空名字的组照样能设（清理别处建出来的）。
    #[test]
    fn xgroup_setid_sends_only_the_position() {
        let command = build_xgroup_setid(b"events", b"", "3-1").unwrap();
        assert_eq!(
            arg_bytes(&command),
            strings(&["XGROUP", "SETID", "events", "", "3-1"])
        );
        assert!(build_xgroup_setid(b"events", b"g", "+").is_err());
    }

    /* ── TTL 命令 ─────────────────────────────────────── */

    fn packed(command: &redis::Cmd) -> String {
        String::from_utf8_lossy(&command.get_packed_command()).to_string()
    }

    #[test]
    fn each_ttl_mode_maps_to_its_own_command() {
        assert!(
            packed(&build_ttl_command(TtlMode::Persist, b"user:1", None, None).unwrap())
                .contains("PERSIST")
        );
        assert!(packed(
            &build_ttl_command(TtlMode::Relative, b"user:1", Some(86400), None).unwrap()
        )
        .contains("EXPIRE"));
        assert!(packed(
            &build_ttl_command(TtlMode::Absolute, b"user:1", Some(1_700_000_000), None).unwrap()
        )
        .contains("EXPIREAT"));
    }

    #[test]
    fn persist_takes_no_value_and_relative_modes_require_one() {
        // PERSIST 只有 key，多带一个数字会变成一条不同的命令
        let persist =
            packed(&build_ttl_command(TtlMode::Persist, b"user:1", Some(60), None).unwrap());
        assert!(!persist.contains("60"));

        assert!(build_ttl_command(TtlMode::Relative, b"user:1", None, None).is_err());
        assert!(build_ttl_command(TtlMode::Absolute, b"user:1", None, None).is_err());
    }

    #[test]
    fn conditions_go_after_the_value_and_persist_refuses_them() {
        let command = build_ttl_command(
            TtlMode::Relative,
            b"user:1",
            Some(86400),
            Some(TtlCondition::Nx),
        )
        .unwrap();
        let text = packed(&command);
        let expire = text.find("EXPIRE").expect("EXPIRE");
        let value = text.find("86400").expect("86400");
        let flag = text.find("NX").expect("NX");
        assert!(
            expire < value && value < flag,
            "wrong argument order: {text:?}"
        );

        for (condition, token) in [
            (TtlCondition::Xx, "XX"),
            (TtlCondition::Gt, "GT"),
            (TtlCondition::Lt, "LT"),
        ] {
            let command = build_ttl_command(
                TtlMode::Absolute,
                b"user:1",
                Some(1_700_000_000),
                Some(condition),
            )
            .unwrap();
            assert!(packed(&command).contains(token));
        }

        // PERSIST 没有条件 flag —— 界面上选「不过期」时条件区整块禁用，
        // 这里是同一条规则的后端一侧
        assert!(
            build_ttl_command(TtlMode::Persist, b"user:1", None, Some(TtlCondition::Nx)).is_err()
        );
    }
}

use super::stream::close_exclusive_bound;
use super::stream_write::{invalid_stream_id, parse_stream_id, stream_fault};
use super::{
    as_map_entries, decode_arg, plain_string, short_text, StreamConsumer, StreamGroup,
    StreamPendingConsumer, StreamPendingEntry, StreamPendingPage, StreamPendingQuery,
    StreamPendingSummary,
};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::RedisText;
use crate::services::connection::{session_runtime, writable_runtime};
use crate::services::redis_values::optional_bytes;
use crate::state::AppState;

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
pub(super) fn translate_group_error(error: AppError) -> AppError {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::values::test_support::{arg_bytes, bulk, command_failed};

    #[test]
    fn a_vanished_group_on_claim_is_translated() {
        let error = translate_group_error(command_failed(
            "NOGROUP No such key 'events' or consumer group 'nope'",
        ));
        assert_eq!(error.payload().code, "redis.stream_no_group");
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
}

use super::count_of;
use super::string::string_window_probe;
use crate::error::{AppError, AppResult};
use crate::models::RedisText;
use crate::services::connection::{session_runtime, writable_runtime};
use crate::services::executor::PipelineTarget;
use crate::services::redis_values::{optional_bytes, text_from_bytes};
use crate::state::AppState;
use serde::Serialize;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}

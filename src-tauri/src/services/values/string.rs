use super::{decode_arg, keep_ttl_refusal};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::RedisText;
use crate::services::capabilities::{self, CapabilityId, CapabilityState};
use crate::services::connection::{session_runtime, writable_runtime};
use crate::services::executor::{PipelineTarget, RedisExecutor};
use crate::services::redis_values::{optional_bytes, text_from_window, DEFAULT_VALUE_LIMIT};
use crate::state::AppState;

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
pub(super) fn string_window_probe(key: &[u8], start: u64, length: u64) -> redis::Pipeline {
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
pub(super) async fn windowed_string_value(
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

#[cfg(test)]
mod tests {
    use super::*;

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
}

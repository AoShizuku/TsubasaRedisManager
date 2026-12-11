use super::string::string_window_probe;
use super::{count_of, decode_args};
use crate::error::{AppError, AppResult};
use crate::services::connection::{session_runtime, writable_runtime};
use crate::services::executor::PipelineTarget;
use crate::services::redis_values::optional_bytes;
use crate::state::AppState;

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

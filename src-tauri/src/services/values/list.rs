use super::{count_of, decode_arg, member_text, ListPage};
use crate::error::AppResult;
use crate::services::capabilities::{self, CapabilityId};
use crate::services::connection::{session_runtime, writable_runtime};
use crate::state::AppState;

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

use super::{
    as_map_entries, count_of, decode_arg, decode_args, member_text, plain_string, ZSetMember,
    ZSetPage,
};
use crate::error::AppResult;
use crate::services::connection::{session_runtime, writable_runtime};
use crate::state::AppState;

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

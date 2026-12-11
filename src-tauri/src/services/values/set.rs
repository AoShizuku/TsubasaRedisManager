use super::{decode_args, member_text, parse_scan_reply, MemberPage};
use crate::error::AppResult;
use crate::services::connection::{session_runtime, writable_runtime};
use crate::state::AppState;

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

use super::as_map_entries;
use crate::error::AppResult;
use crate::services::connection::session_runtime;
use crate::services::redis_values::optional_bytes;
use crate::state::AppState;
use serde::Serialize;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}

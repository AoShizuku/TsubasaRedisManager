use super::stream_write::parse_stream_id;
use super::{as_map_entries, count_of, pairs_to_entries, plain_string, StreamEntry, StreamPage};
use crate::error::AppResult;
use crate::services::connection::session_runtime;
use crate::state::AppState;

/* ── STREAM ───────────────────────────────────────────── */

/// 把 `(ms-seq` 开区间端点换成相邻的闭区间 ID；`None` 表示区间必然为空。
///
/// `(` 开区间语法是 Redis 6.2 才有的，5.x / 6.0 一律回 `Invalid stream ID`，
/// 续页（前端从上一批的边界 ID 开排他）第二页起就失败。Stream ID 是两段 u64，
/// 相邻 ID 算得出来，所以这里不按版本分支，所有服务端走同一条路径。
///
/// `is_start` 是逻辑下界（与 `rev` 无关）：下界取后继，上界取前驱。
/// 解析不了的形态（`-` / `+`、不完整 ID）原样交给服务端裁决。
pub(super) fn close_exclusive_bound(bound: &str, is_start: bool) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}

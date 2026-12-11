use super::context::require_session_runtime;
use super::scan::normalize_scan_count;
use crate::error::AppResult;
use crate::models::KeyEntry;
use crate::services::executor::RedisExecutor;
use crate::services::{cluster, connection};
use crate::state::AppState;
use std::collections::HashMap;

pub fn build_scan_command(cursor: &str, pattern: Option<&str>, count: usize) -> redis::Cmd {
    let mut command = redis::cmd("SCAN");
    command.arg(cursor);
    if let Some(pattern) = pattern.map(str::trim).filter(|value| !value.is_empty()) {
        command.arg("MATCH").arg(pattern);
    }
    command.arg("COUNT").arg(normalize_scan_count(Some(count)));
    command
}

/// 一批 key 及其 pipeline 落点。
///
/// 集群下**不能拿跨槽位的一批去 pipeline** —— redis-rs 只按第一条命令路由整个
/// pipeline，其余的会先被打到错误的节点，被 MOVED 拒掉后再逐条转发——结果正确，
/// 但每条多一跳（见 `doc/backend/cluster.md`「Pipeline 必须说明落点」）。所以扫描出来的 key 必须带着"从哪个节点
/// 来的"一起往下传，下游才能整批发。`node` 为 `None` 的两种情况：单机（落点被
/// 忽略），以及用户勾选来的跨槽位显式列表（只能逐 key）。
pub struct KeyBatch {
    /// 原始字节：key 可以不是 UTF-8，下游的写命令照原样发回去。
    pub keys: Vec<Vec<u8>>,
    pub node: Option<(String, u16)>,
}

/// 一页扫描结果。单机只有一批，集群下每个主节点一批。
pub struct ScanPage {
    pub cursor: String,
    pub batches: Vec<KeyBatch>,
}

impl ScanPage {
    /// 拍平成一串 key。不关心落点的调用方（内存分析）用这个。
    fn flatten(self) -> (String, Vec<Vec<u8>>) {
        (
            self.cursor,
            self.batches
                .into_iter()
                .flat_map(|batch| batch.keys)
                .collect(),
        )
    }
}

/// 扫描一页并保留每批 key 的落点。
///
/// 与 `scan_one_page` 是同一份逻辑的两个视图 —— 扫描只有一处实现，
/// 免得集群游标的编解码出现第二份。
pub async fn scan_one_page_with_nodes(
    executor: &mut RedisExecutor,
    cursor: &str,
    pattern: Option<&str>,
    count: usize,
) -> AppResult<ScanPage> {
    if executor.is_cluster() {
        return scan_cluster_one_page(executor, cursor, pattern, count).await;
    }

    let value = executor
        .query_raw(build_scan_command(cursor, pattern, count))
        .await?;
    let (cursor, keys) = connection::parse_scan_response(value)?;
    Ok(ScanPage {
        cursor,
        batches: vec![KeyBatch { keys, node: None }],
    })
}

pub async fn scan_one_page(
    executor: &mut RedisExecutor,
    cursor: &str,
    pattern: Option<&str>,
    count: usize,
) -> AppResult<(String, Vec<Vec<u8>>)> {
    Ok(scan_one_page_with_nodes(executor, cursor, pattern, count)
        .await?
        .flatten())
}

/// 扫一页并给每个 key 补上类型（`with_ttl` 时再补一批 `TTL`）。
///
/// 树的契约是「SCAN 返回的 key 自带类型」（`doc/backend/tasks.md`「事件项带 keyType」），任务路径
/// 与取值路径（`redis_scan_keys`）必须给出同一形状，所以注解复用
/// `connection::annotate_keys`，且发生在同一次持锁交互里。集群下每批 key 来自
/// 同一个主节点，注解 pipeline 必须整批打回那个节点 —— 跨槽位的 pipeline
/// 会被整个路由到错误的节点，这正是 `ScanPage` 保留落点的原因。
///
/// 错误口径与取值路径一致：单条 `TYPE` / `TTL` 被 ACL 挡掉时 pipeline 开着
/// `ignore_errors`，`annotate_keys` 用 `optional_value` 逐格读，那一格降级成
/// `None`、不影响别的 key；整批失败意味着连接层已经坏了 —— 与 SCAN 本身失败
/// 同一处置，往上抛、由调用方把任务判失败。
///
/// 与 `scan_one_page` 一样是 `pub` 的：e2e 直接驱动真正接触服务端的这一层。
pub async fn scan_and_annotate_one_page(
    executor: &mut RedisExecutor,
    cursor: &str,
    pattern: Option<&str>,
    count: usize,
    with_ttl: bool,
) -> AppResult<(String, Vec<KeyEntry>)> {
    let page = scan_one_page_with_nodes(executor, cursor, pattern, count).await?;
    let mut entries = Vec::new();
    for batch in page.batches {
        let mut annotated =
            connection::annotate_keys(executor, batch.keys, with_ttl, batch.node).await?;
        entries.append(&mut annotated);
    }
    Ok((page.cursor, entries))
}

pub(super) async fn scan_page_for_connection(
    state: &AppState,
    connection_id: &str,
    cursor: &str,
    pattern: Option<&str>,
    count: usize,
) -> AppResult<(String, Vec<Vec<u8>>)> {
    let runtime = require_session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    scan_one_page(&mut executor, cursor, pattern, count).await
}

/// 同上，但保留每批 key 的落点。批量 TTL 用它 —— 丢了落点，
/// 集群下就只能逐 key 串行。
pub(super) async fn scan_page_with_nodes_for_connection(
    state: &AppState,
    connection_id: &str,
    cursor: &str,
    pattern: Option<&str>,
    count: usize,
) -> AppResult<ScanPage> {
    let runtime = require_session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    scan_one_page_with_nodes(&mut executor, cursor, pattern, count).await
}

async fn scan_cluster_one_page(
    executor: &mut RedisExecutor,
    cursor: &str,
    pattern: Option<&str>,
    count: usize,
) -> AppResult<ScanPage> {
    let nodes = connection::query_cluster_nodes(executor).await?;
    let masters = cluster::parse_master_nodes(&nodes)?;
    let cursors = connection::decode_cluster_scan_cursor(cursor, &masters)?;
    let is_initial_scan = cursor == "0";
    let mut next_cursors = HashMap::new();
    let mut batches = Vec::new();

    for master in masters {
        let endpoint = master.endpoint();
        let node_cursor = cursors.get(&endpoint).map(String::as_str).unwrap_or("0");
        if !is_initial_scan && node_cursor == "0" {
            continue;
        }

        let value = executor
            .query_cluster_node_raw(
                build_scan_command(node_cursor, pattern, count),
                master.host.clone(),
                master.port,
            )
            .await?;
        let (next_cursor, node_keys) = connection::parse_scan_response(value)?;
        // 这一批的 key 全部落在该节点持有的槽位上 —— 留住这个信息，
        // 下游（批量 TTL）才能整批 pipeline 打给它而不是逐 key 串行。
        if !node_keys.is_empty() {
            batches.push(KeyBatch {
                keys: node_keys,
                node: Some((master.host, master.port)),
            });
        }
        if next_cursor != "0" {
            next_cursors.insert(endpoint, next_cursor);
        }
    }

    Ok(ScanPage {
        cursor: connection::encode_cluster_scan_cursor(&next_cursors),
        batches,
    })
}

#[cfg(test)]
mod tests {
    use super::build_scan_command;

    #[test]
    fn builds_scan_command_with_pattern_and_count() {
        let command = build_scan_command("42", Some("user:*"), 50);
        let packed = packed_command_string(&command);

        assert_ordered_tokens(&packed, &["SCAN", "42", "MATCH", "user:*", "COUNT", "50"]);
    }

    #[test]
    fn build_scan_command_ignores_blank_pattern_and_defaults_zero_count() {
        let command = build_scan_command("0", Some("   "), 0);
        let packed = packed_command_string(&command);

        assert!(packed.contains("SCAN"));
        assert!(packed.contains("2000"));
        assert!(!packed.contains("MATCH"));
    }

    fn packed_command_string(command: &redis::Cmd) -> String {
        String::from_utf8_lossy(&command.get_packed_command()).to_string()
    }

    fn assert_ordered_tokens(packed: &str, tokens: &[&str]) {
        let mut offset = 0;
        for token in tokens {
            let index = packed[offset..]
                .find(token)
                .unwrap_or_else(|| panic!("packed command missing token {token:?}: {packed:?}"));
            offset += index + token.len();
        }
    }
}

use super::context::{
    require_connection_name, require_session_runtime, spawn_task, TaskCounts, TaskCtx,
    TaskEventSink,
};
use super::registry::KeyProgressUpdate;
use super::scan_estimate::ScanProgressEstimator;
use super::scan_page::scan_and_annotate_one_page;
use crate::error::AppResult;
use crate::state::AppState;
use std::time::{Duration, Instant};

/// 扫描任务批间 pacing 的上限：页间睡「上一页的实测耗时」，封顶在此值。
///
/// 串行 SCAN 对服务端的占用上界是 t_scan / (t_scan + RTT)：每页命令之间隔着
/// 一个完整往返，Redis 在间隙里服务别人。WAN 上 RTT 本身就是几十上百毫秒，
/// 占空比天然低；**本机连生产实例时 RTT 近乎为零**，全速循环会把占空比推向
/// 100%。睡等量于上一页的实测耗时把占空比压回 ~50%，且等待随实际开销缩放：
/// 曾经的固定 40ms 按「百万 key 多等 20 秒」论证，到千万级库就线性放大成
/// 主导成本（3356 万 key ≈ 1.7 万页 × 40ms ≈ 11 分钟纯睡眠，扫描本身
/// 不到 1 分钟）——搜索是用户盯着等的前台路径，等不起按最坏假设付费。
/// 封顶 40ms 是给 WAN 的：页耗时被 RTT 主导时占空比本来就低，
/// 不该再对着 RTT 翻倍等待。
/// 游标已归零（最后一页）不睡 —— 任务该立刻完成。
/// 见 `doc/backend/tasks.md`「节流：按占空比自适应」。
const SCAN_TASK_PACING_CAP: Duration = Duration::from_millis(40);

pub async fn start_load_all_keys_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    options: crate::models::KeyScanTaskOptions,
) -> AppResult<crate::models::TaskStarted> {
    start_scan_task(sink, state, connection_id, "load_all_keys", options).await
}

pub async fn start_search_keys_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    options: crate::models::KeyScanTaskOptions,
) -> AppResult<crate::models::TaskStarted> {
    start_scan_task(sink, state, connection_id, "search_keys", options).await
}

async fn start_scan_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    task_type: &str,
    options: crate::models::KeyScanTaskOptions,
) -> AppResult<crate::models::TaskStarted> {
    let connection_name = require_connection_name(state, &connection_id).await?;
    let run = ScanRun {
        pattern: normalize_scan_pattern(options.pattern),
        count: normalize_scan_count(options.count),
        with_ttl: options.with_ttl.unwrap_or(false),
    };
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        task_type.into(),
        vec![],
        move |ctx| run_scan_task(ctx, run),
    )
    .await
}

struct ScanRun {
    pattern: Option<String>,
    count: usize,
    with_ttl: bool,
}

async fn run_scan_task(ctx: TaskCtx, run: ScanRun) {
    let ScanRun {
        pattern,
        count,
        with_ttl,
    } = run;
    let mut cursor = "0".to_string();
    let mut counts = TaskCounts::default();
    // 单机估算器零网络交互，首页持锁间隙顺手建；集群的要逐节点采集
    // DBSIZE 权重（按节点 DBSIZE 加权聚合，见 `doc/backend/tasks.md`「扫描任务：只报命中数」），
    // 挪到首页事件之后、executor 锁外短持锁进行 —— 晚一页就位可接受，
    // 就位前 estimated_progress 为 None 本来就是合法状态。
    let mut estimator: Option<ScanProgressEstimator> = None;

    loop {
        if ctx.stop_if_cancelled().await {
            return;
        }

        // 窗口隐藏时前端把任务暂停（`redis_set_task_paused`），恢复后从当前
        // 游标继续。等待发生在页间、executor 锁之外 —— 暂停中的任务不挡
        // 交互命令。等待期间的取消由紧随其后的检查兜住。
        ctx.wait_while_paused().await;
        if ctx.stop_if_cancelled().await {
            return;
        }

        let runtime = match require_session_runtime(&ctx.state, &ctx.connection_id).await {
            Ok(runtime) => runtime,
            Err(error) => {
                ctx.fail(&error).await;
                return;
            }
        };

        let (page, page_cost) = {
            let mut executor = runtime.executor.lock().await;
            // is_cluster 只看枚举变体，不发命令；集群估算器的采集有真 RTT，
            // 绝不放进这次持锁交互（见下面 pacing 分支）。
            if estimator.is_none() && !executor.is_cluster() {
                estimator = Some(ScanProgressEstimator::standalone());
            }
            // 计时在锁内起 —— 锁等待是交互命令在用连接，不是服务端为这一页
            // 付出的开销，计进去会放大 pacing。
            let started = Instant::now();
            let page = scan_and_annotate_one_page(
                &mut executor,
                &cursor,
                pattern.as_deref(),
                count,
                with_ttl,
            )
            .await;
            (page, started.elapsed())
        };

        if ctx.stop_if_cancelled().await {
            return;
        }

        let (next_cursor, entries) = match page {
            Ok(page) => page,
            Err(error) => {
                ctx.fail(&error).await;
                return;
            }
        };

        // 已返回的 key 数：processed 与 succeeded 是同一个数（doc/backend/tasks.md「扫描任务：只报命中数」）
        counts.processed += entries.len() as u64;
        counts.succeeded += entries.len() as u64;
        // 近似进度从**返回的**游标算：首个非零游标即暴露表的位宽。
        let estimated_progress = estimator
            .as_mut()
            .and_then(|estimator| estimator.observe(&next_cursor));
        // 空页也发：MATCH 稀疏时整页可能一个不中，此时只有估算在前进 ——
        // 不发事件，前端的「约 P%」就停在上一页。页间 pacing 等量于页耗时，
        // 本机全空页的最坏情况也就几百条/秒，仍低于 Monitor 的千条级，
        // 这个频道扛得住。
        ctx.report_keys(
            KeyProgressUpdate {
                counts,
                estimated_progress,
            },
            entries,
        )
        .await;

        cursor = next_cursor;
        match scan_pacing_delay(&cursor, page_cost) {
            // 游标归零 = 最后一页：立刻完成，不再 pacing。
            None => {
                ctx.complete().await;
                return;
            }
            Some(delay) => {
                // 集群估算器在首页事件之后、页间隙就位：`for_executor` 内部
                // 逐节点短持锁采集 DBSIZE。曾经放在首页扫描的同一次持锁
                // 交互里串行 N 个 RTT —— 大集群/慢节点下同会话的交互命令
                // 会被挡住整段采集时长。
                if estimator.is_none() {
                    estimator = Some(ScanProgressEstimator::for_executor(&runtime.executor).await);
                }
                tokio::time::sleep(delay).await
            }
        }
    }
}

/// 下一页之前该不该睡、睡多久。`None` 表示游标已归零（最后一页）——
/// 不睡，任务立刻完成。占空比与封顶的论证见 `SCAN_TASK_PACING_CAP`。
fn scan_pacing_delay(next_cursor: &str, page_cost: Duration) -> Option<Duration> {
    (next_cursor != "0").then_some(page_cost.min(SCAN_TASK_PACING_CAP))
}

pub fn normalize_scan_count(count: Option<usize>) -> usize {
    match count {
        Some(value) if value > 0 => value,
        _ => 2000,
    }
}

pub fn normalize_scan_pattern(pattern: Option<String>) -> Option<String> {
    pattern.filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::{
        normalize_scan_count, normalize_scan_pattern, scan_pacing_delay, SCAN_TASK_PACING_CAP,
    };
    use crate::models::{KeyScanTaskOptions, TaskEventItem};
    use crate::services::redis_values::text_from_bytes;
    use std::time::Duration;

    #[test]
    fn serializes_scan_key_items_with_camel_case_payloads() {
        let annotated = TaskEventItem::Key {
            key: text_from_bytes(b"user:1"),
            key_type: Some("string".into()),
            ttl: Some(120),
        };
        let bare = TaskEventItem::Key {
            key: text_from_bytes(b"user:2"),
            key_type: None,
            ttl: None,
        };

        assert_eq!(
            serde_json::to_value(annotated).unwrap(),
            serde_json::json!({
                "type": "key",
                "key": { "text": "user:1", "base64": null, "totalBytes": null },
                "keyType": "string",
                "ttl": 120
            })
        );
        assert_eq!(
            serde_json::to_value(bare).unwrap(),
            serde_json::json!({
                "type": "key",
                "key": { "text": "user:2", "base64": null, "totalBytes": null },
                "keyType": null,
                "ttl": null
            })
        );
    }

    #[test]
    fn deserializes_key_scan_task_options_with_camel_case_payloads() {
        let options: KeyScanTaskOptions = serde_json::from_value(serde_json::json!({
            "pattern": "user:*",
            "count": 2000,
            "withTtl": true
        }))
        .unwrap();

        assert_eq!(options.pattern.as_deref(), Some("user:*"));
        assert_eq!(options.count, Some(2000));
        assert_eq!(options.with_ttl, Some(true));

        // withTtl 缺省时也要能解 —— 语义与取值路径一致：缺省不取
        let options: KeyScanTaskOptions =
            serde_json::from_value(serde_json::json!({ "pattern": null, "count": null })).unwrap();
        assert_eq!(options.with_ttl, None);
    }

    #[test]
    fn scan_pacing_matches_page_cost_capped_but_not_after_final_page() {
        // 最后一页无论页耗时多少都不睡
        assert_eq!(scan_pacing_delay("0", Duration::from_millis(3)), None);
        // 本机：睡等量于上一页实测耗时，占空比 ~50%
        assert_eq!(
            scan_pacing_delay("1729", Duration::from_millis(3)),
            Some(Duration::from_millis(3))
        );
        // WAN：页耗时被 RTT 主导时封顶，不比固定间隔时代慢
        assert_eq!(
            scan_pacing_delay("1729", Duration::from_millis(180)),
            Some(SCAN_TASK_PACING_CAP)
        );
        assert_eq!(
            scan_pacing_delay(
                r#"cluster:{"127.0.0.1:7001":"88"}"#,
                Duration::from_millis(5)
            ),
            Some(Duration::from_millis(5))
        );
    }

    #[test]
    fn normalizes_scan_options() {
        assert_eq!(normalize_scan_count(None), 2000);
        assert_eq!(normalize_scan_count(Some(0)), 2000);
        assert_eq!(normalize_scan_count(Some(25)), 25);
        assert_eq!(normalize_scan_pattern(None), None);
        assert_eq!(normalize_scan_pattern(Some("".into())), None);
        assert_eq!(normalize_scan_pattern(Some("   ".into())), None);
        assert_eq!(
            normalize_scan_pattern(Some("user:*".into())),
            Some("user:*".into())
        );
        assert_eq!(
            normalize_scan_pattern(Some(" user:* ".into())),
            Some(" user:* ".into())
        );
    }
}

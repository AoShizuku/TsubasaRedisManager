use crate::services::{cluster, connection};
use crate::state::RedisExecutorHandle;
use redis::FromRedisValue;
use std::collections::HashMap;

/* ── 扫描进度的近似估算（doc/backend/tasks.md「扫描任务：只报命中数」）─────────────────
SCAN 游标是反转二进制迭代：把游标的低 `bits` 位反转就得到一个随扫描
单调递增的迭代序号，`rev_bits(cursor) / 2^bits` 即近似进度。表的位宽
不用问服务端 —— 首个非零游标的位宽就是它（首批返回的游标 ≈ 表大小/2），
rehash 扩表时观测到更宽的游标再抬高。
已知的失真来源（正因如此显示必须带「约」）：rehash 期间游标序列抖动、
大批删除后表大小与 DBSIZE 脱节、集群加权用的 DBSIZE 只在任务开始时
取一次。对外估算值做单调不减约束（任务内高水位），抖动不外泄。 */

/// 扫描任务的近似进度估算器。`pub` 是给 e2e 的：把真实服务端回的游标序列
/// 直接喂进来，断言估算单调不减、扫完收在 1.0。
pub struct ScanProgressEstimator {
    kind: ScanEstimatorKind,
    /// 对外的单调高水位：位宽抬高让分母翻倍、集群节点间的推进不均，
    /// 都可能让原始估算回落，这里只允许不减。
    high_water: Option<f64>,
}

enum ScanEstimatorKind {
    Standalone(NodeScanEstimator),
    Cluster(ClusterScanEstimator),
}

/// 单个节点（或单机实例）的游标估算。
#[derive(Default)]
struct NodeScanEstimator {
    /// 观测到的最大游标位宽；0 = 尚无信息。
    bits: u32,
    /// 节点内高水位。
    fraction: Option<f64>,
}

impl NodeScanEstimator {
    /// 喂一个观测到的**下一页游标**。返回 `None` 仅当从未观测成功过
    /// （首页之前 / 游标解析不出来）；游标归零 = 该节点扫完 = 1.0。
    fn observe(&mut self, cursor: &str) -> Option<f64> {
        let next = if cursor == "0" {
            Some(1.0)
        } else {
            cursor
                .parse::<u64>()
                .ok()
                .filter(|value| *value > 0)
                .map(|value| {
                    self.bits = self.bits.max(64 - value.leading_zeros());
                    reversed_cursor_fraction(value, self.bits)
                })
        };
        if let Some(next) = next {
            self.fraction = Some(self.fraction.map_or(next, |current| current.max(next)));
        }
        self.fraction
    }
}

/// `rev_bits(cursor) / 2^bits`。调用方保证 `bits >= 游标的位宽 >= 1`。
fn reversed_cursor_fraction(cursor: u64, bits: u32) -> f64 {
    let reversed = cursor.reverse_bits() >> (64 - bits);
    (reversed as f64 / 2f64.powi(bits as i32)).min(1.0)
}

/// 集群：对合成游标里的每个节点独立估算，按节点 DBSIZE 加权聚合。
struct ClusterScanEstimator {
    /// 任务启动时的主节点端点（`host:port`）。合成游标里**缺席**的端点
    /// 意味着该节点游标已归零（`encode_cluster_scan_cursor` 只保留非零
    /// 游标）—— 已扫完，计 100%。
    endpoints: Vec<String>,
    /// 端点 → DBSIZE 权重；`None` = 等权（取权重失败的退化，见
    /// `cluster_estimator_inputs`）。
    weights: Option<HashMap<String, f64>>,
    nodes: HashMap<String, NodeScanEstimator>,
}

impl ClusterScanEstimator {
    fn observe(&mut self, cursor: &str) -> Option<f64> {
        if cursor == "0" {
            return Some(1.0);
        }
        // 编解码只有一处实现（connection.rs，`scan_one_page` 的注释原话）。
        // masters 参数只在游标为 "0" 的引导页用到，上面已排除，传空即可。
        let Ok(remaining) = connection::decode_cluster_scan_cursor(cursor, &[]) else {
            return None;
        };
        // 拓扑漂移（resharding 加主节点）时合成游标里可能出现启动时
        // 没见过的端点，补进分母，别让它凭空拉高进度。
        let mut endpoints: Vec<&str> = self.endpoints.iter().map(String::as_str).collect();
        for endpoint in remaining.keys() {
            if !self.endpoints.iter().any(|known| known == endpoint) {
                endpoints.push(endpoint);
            }
        }
        if endpoints.is_empty() {
            return None;
        }

        let mut weighted = 0_f64;
        let mut total_weight = 0_f64;
        for endpoint in endpoints {
            let fraction = match remaining.get(endpoint) {
                // 缺席 = 游标已归零 = 该节点已扫完
                None => 1.0,
                Some(node_cursor) => self
                    .nodes
                    .entry(endpoint.to_string())
                    .or_default()
                    .observe(node_cursor)
                    .unwrap_or(0.0),
            };
            let weight = self.weight_of(endpoint);
            weighted += fraction * weight;
            total_weight += weight;
        }
        (total_weight > 0.0).then(|| weighted / total_weight)
    }

    fn weight_of(&self, endpoint: &str) -> f64 {
        let Some(weights) = &self.weights else {
            return 1.0;
        };
        weights.get(endpoint).copied().unwrap_or_else(|| {
            // 启动后才出现的节点没有权重：按已知权重的均值计 ——
            // 比 0（无视它）或 1（几乎无视它）都更接近真相。
            if weights.is_empty() {
                1.0
            } else {
                weights.values().sum::<f64>() / weights.len() as f64
            }
        })
    }
}

impl ScanProgressEstimator {
    pub fn standalone() -> Self {
        Self {
            kind: ScanEstimatorKind::Standalone(NodeScanEstimator::default()),
            high_water: None,
        }
    }

    fn cluster(endpoints: Vec<String>, weights: Option<HashMap<String, f64>>) -> Self {
        Self {
            kind: ScanEstimatorKind::Cluster(ClusterScanEstimator {
                endpoints,
                weights,
                nodes: HashMap::new(),
            }),
            high_water: None,
        }
    }

    /// 按 executor 的形态建估算器。集群下要发一轮每节点 DBSIZE，每条命令
    /// 各自短持锁（见 `cluster_estimator_inputs`）—— 调用方**不要**在已经
    /// 持有 executor 锁时调用，否则第一次内部加锁就死锁。
    pub async fn for_executor(executor: &RedisExecutorHandle) -> Self {
        let is_cluster = executor.lock().await.is_cluster();
        if !is_cluster {
            return Self::standalone();
        }
        let (endpoints, weights) = cluster_estimator_inputs(executor).await;
        Self::cluster(endpoints, weights)
    }

    /// 喂一个 `scan_and_annotate_one_page` 返回的游标（单机裸游标或
    /// `cluster:{json}` 合成游标），返回单调不减的近似进度（0..=1）。
    /// `None` = 尚无信息（估算不可用，前端不显示百分比）。
    pub fn observe(&mut self, next_cursor: &str) -> Option<f64> {
        let raw = match &mut self.kind {
            ScanEstimatorKind::Standalone(node) => node.observe(next_cursor),
            ScanEstimatorKind::Cluster(cluster) => cluster.observe(next_cursor),
        };
        if let Some(raw) = raw {
            let clamped = raw.clamp(0.0, 1.0);
            self.high_water = Some(self.high_water.map_or(clamped, |hw| hw.max(clamped)));
        }
        self.high_water
    }
}

/// 集群估算的准备工作：主节点列表 + 每节点一条 DBSIZE 作权重。
/// 任务开始时取一次就够 —— 估算本来就是近似的，不追着 keyspace 变化跑。
///
/// **不长持 executor 锁**：CLUSTER NODES 与每节点 DBSIZE 各自短持锁发一条，
/// 间隙里同会话的交互命令照常插队 —— 把 N 个 RTT 串进一次持锁交互，
/// 大集群/慢节点下会话会卡住整段采集时长。代价是采集间隙 keyspace 可能
/// 变动，但估算本来就是近似的（显示带「约」），一致性不值得拿卡顿换。
///
/// **任一节点的 DBSIZE 取不到（ACL / rename-command）就整体退化为等权**：
/// 槽位默认均匀分布、节点体量通常同量级，等权仍是单调且量级正确的估算，
/// 为一个权限细节丢掉整条进度不值；而真权重与凭空凑的权重混在一起
/// 比全部等权更歪，所以是整体退化而不是逐节点补缺。全空库（权重和为 0）
/// 同理退化 —— 加权平均的分母不能是 0。
async fn cluster_estimator_inputs(
    executor: &RedisExecutorHandle,
) -> (Vec<String>, Option<HashMap<String, f64>>) {
    let masters = {
        let mut executor = executor.lock().await;
        match connection::query_cluster_nodes(&mut executor).await {
            Ok(nodes) => cluster::parse_master_nodes(&nodes).unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    };
    let endpoints: Vec<String> = masters.iter().map(|master| master.endpoint()).collect();

    let mut weights = HashMap::new();
    for master in &masters {
        let size = {
            let mut executor = executor.lock().await;
            match executor
                .query_cluster_node_raw(redis::cmd("DBSIZE"), master.host.clone(), master.port)
                .await
            {
                Ok(value) => i64::from_redis_value(value).ok(),
                Err(_) => None,
            }
        };
        match size {
            Some(size) if size >= 0 => {
                weights.insert(master.endpoint(), size as f64);
            }
            _ => return (endpoints, None),
        }
    }
    if endpoints.is_empty() || weights.values().sum::<f64>() <= 0.0 {
        (endpoints, None)
    } else {
        (endpoints, Some(weights))
    }
}

#[cfg(test)]
mod tests {
    use super::{reversed_cursor_fraction, ScanProgressEstimator};

    /* ── 扫描进度的近似估算（doc/backend/tasks.md「扫描任务：只报命中数」）─────────────────── */

    #[test]
    fn reversed_cursor_fraction_maps_cursors_to_iteration_order() {
        // 表大小 16（位宽 4）：游标序列是 rev(t)，t = 1, 2, 3 → 8, 4, 12
        assert_eq!(reversed_cursor_fraction(8, 4), 1.0 / 16.0);
        assert_eq!(reversed_cursor_fraction(4, 4), 2.0 / 16.0);
        assert_eq!(reversed_cursor_fraction(12, 4), 3.0 / 16.0);
    }

    #[test]
    fn standalone_estimator_is_monotonic_over_a_cursor_sequence() {
        let mut estimator = ScanProgressEstimator::standalone();
        // 首页之前（以及解析不出的游标）尚无位宽信息：None，前端不显示
        assert_eq!(estimator.observe("not-a-cursor"), None);

        // 位宽 4 的完整前几步：rev(t)，t = 1..=5 → 8, 4, 12, 2, 10
        let mut last = 0.0;
        for cursor in ["8", "4", "12", "2", "10", "0"] {
            let estimate = estimator.observe(cursor).unwrap();
            assert!(
                estimate >= last,
                "estimate regressed at cursor {cursor}: {estimate} < {last}"
            );
            last = estimate;
        }
        assert_eq!(last, 1.0, "zero cursor should report completion");
    }

    #[test]
    fn standalone_estimator_does_not_regress_when_bit_width_grows() {
        let mut estimator = ScanProgressEstimator::standalone();
        // 位宽 3 的观测：4 = rev(1) → 1/8
        assert_eq!(estimator.observe("4"), Some(1.0 / 8.0));
        // rehash 扩表后冒出位宽 4 的游标：原始估算回落到 1/16，高水位不回退
        assert_eq!(estimator.observe("8"), Some(1.0 / 8.0));
        // 推进超过高水位后恢复正常上行
        assert_eq!(estimator.observe("12"), Some(3.0 / 16.0));
    }

    #[test]
    fn estimator_reports_completion_when_a_single_page_scans_everything() {
        let mut estimator = ScanProgressEstimator::standalone();
        assert_eq!(estimator.observe("0"), Some(1.0));
    }

    fn cluster_cursor(entries: &[(&str, &str)]) -> String {
        let map: std::collections::HashMap<String, String> = entries
            .iter()
            .map(|(endpoint, cursor)| (endpoint.to_string(), cursor.to_string()))
            .collect();
        // 复用 connection.rs 的唯一一份编码实现构造观测输入
        crate::services::connection::encode_cluster_scan_cursor(&map)
    }

    #[test]
    fn cluster_estimator_weights_nodes_by_dbsize_and_counts_finished_nodes_as_full() {
        let weights = std::collections::HashMap::from([
            ("a:7000".to_string(), 3000.0),
            ("b:7001".to_string(), 1000.0),
        ]);
        let mut estimator =
            ScanProgressEstimator::cluster(vec!["a:7000".into(), "b:7001".into()], Some(weights));

        // 两个节点都在 1/16 处：加权平均仍是 1/16
        let first = estimator
            .observe(&cluster_cursor(&[("a:7000", "8"), ("b:7001", "8")]))
            .unwrap();
        assert!((first - 1.0 / 16.0).abs() < 1e-9);

        // a 扫完（合成游标里缺席 = 游标归零）计 100%，b 推进到 2/16：
        // (3000 × 1 + 1000 × 0.125) / 4000
        let second = estimator
            .observe(&cluster_cursor(&[("b:7001", "4")]))
            .unwrap();
        assert!((second - 0.78125).abs() < 1e-9);

        // 全部归零时编码器给的就是 "0"
        assert_eq!(estimator.observe("0"), Some(1.0));
    }

    #[test]
    fn cluster_estimator_falls_back_to_equal_weights_without_dbsize() {
        let mut estimator =
            ScanProgressEstimator::cluster(vec!["a:7000".into(), "b:7001".into()], None);
        // a 扫完计 100%，b 在 1/16：等权平均 (1 + 0.0625) / 2
        let estimate = estimator
            .observe(&cluster_cursor(&[("b:7001", "8")]))
            .unwrap();
        assert!((estimate - 0.53125).abs() < 1e-9);
    }

    #[test]
    fn cluster_estimator_high_water_survives_topology_drift() {
        let mut estimator = ScanProgressEstimator::cluster(vec!["a:7000".into()], None);
        let first = estimator
            .observe(&cluster_cursor(&[("a:7000", "2")]))
            .unwrap();
        // 拓扑漂移：合成游标里冒出启动时没见过的节点，原始聚合值被拉低，
        // 对外的高水位不回退
        let second = estimator
            .observe(&cluster_cursor(&[("a:7000", "2"), ("c:7002", "8")]))
            .unwrap();
        assert!(
            second >= first,
            "aggregate estimate regressed: {second} < {first}"
        );
    }
}

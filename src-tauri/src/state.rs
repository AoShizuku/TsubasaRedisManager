use std::collections::HashMap;
use std::sync::{atomic::AtomicBool, Arc, OnceLock};
use tokio::sync::Mutex;

use crate::models::{ConnectionConfig, TaskStatus};
use crate::services::capabilities::{
    Capabilities, Capability, CapabilityChangeEvent, CapabilityId, CapabilityReason,
    CapabilityState,
};
use crate::services::executor::RedisExecutor;

pub type RedisExecutorHandle = Arc<Mutex<RedisExecutor>>;
pub type RedisSessionRuntimeHandle = Arc<RedisSessionRuntime>;

pub enum SessionResource {
    SshTunnel(crate::services::ssh::SshTunnel),
}

pub struct RedisSessionRuntime {
    pub executor: RedisExecutorHandle,
    pub resources: Vec<SessionResource>,
    /// 建连时探测的能力，运行时可被降级（`capabilities::degrade`）。会话级，不跨会话缓存。
    /// 同步锁：临界区只有一次 map 读写，不跨 await。
    pub capabilities: std::sync::Mutex<Capabilities>,
}

impl RedisSessionRuntime {
    pub fn capability(&self, id: CapabilityId) -> Capability {
        self.capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&id)
            .cloned()
            .unwrap_or(Capability {
                state: CapabilityState::Unknown,
                usable: true,
                reason: CapabilityReason::ProbeUnavailable,
            })
    }

    pub fn set_capability(&self, id: CapabilityId, capability: Capability) {
        self.capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, capability);
    }
}

/// 能力变化的出口。命令层在 `setup` 里注入 `app.emit`；无窗口的集成测试不注入，
/// 同 `task::TaskEventSink` 的做法。
pub type CapabilitySink = Arc<dyn Fn(CapabilityChangeEvent) + Send + Sync>;

pub struct RedisSession {
    pub connection_name: String,
    pub readonly: bool,
    pub config: ConnectionConfig,
    pub runtime: RedisSessionRuntimeHandle,
}

pub struct TaskRecord {
    /// 单 Key 克隆进入提交后不再受取消影响，必须报告实际写入结果。
    pub committing: bool,
    pub task_id: String,
    pub connection_id: String,
    pub connection_name: String,
    pub task_type: String,
    pub status: TaskStatus,
    pub processed: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub total: Option<u64>,
    /// 扫描类任务的近似进度（0..=1，`models::TaskStatusSnapshot` 的同名字段）。
    /// 只有 `run_scan_task` 写它，其余任务恒为 `None`。
    pub estimated_progress: Option<f64>,
    /// 快照上那句话（完成摘要、失败原因、克隆进展）；英文兜底由它生成。
    pub notice: Option<crate::models::TaskNotice>,
    pub cancel: Arc<AtomicBool>,
    /// 暂停标志，与 `cancel` 同一模式（注册表持有、任务循环轮询）。
    ///
    /// **刻意不是一个 `TaskStatus`**：暂停服务的是「窗口隐藏时停手」，
    /// 用户根本不在看界面，不需要一个 UI 状态；加状态枚举会级联到前端
    /// 所有任务消费点。目前只有扫描任务在页间检查它。
    pub paused: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct TransientSecretsStore {
    entries: HashMap<String, crate::models::TransientSecrets>,
    /// 按连接 key 递增的清除代数：防止在途的 `open_connection().await` 结束后把保存/删除前
    /// 传入的旧临时秘密写回缓存。
    versions: HashMap<String, u64>,
}

#[derive(Clone, Default)]
pub struct AppState {
    pub clone_tasks: Arc<Mutex<HashMap<String, crate::models::CloneTaskSnapshot>>>,
    pub sessions: Arc<Mutex<HashMap<String, RedisSession>>>,
    pub tasks: Arc<Mutex<HashMap<String, TaskRecord>>>,
    pub capability_sink: Arc<OnceLock<CapabilitySink>>,
    /// 进程内临时秘密（按连接 key 索引，不落盘）。仅在「仅本次使用」建连成功后写入，
    /// 供切 DB 复用；连接保存或删除时清除。同步锁：临界区只有一次 map 读写，不跨 await。
    pub transient_secrets: Arc<std::sync::Mutex<TransientSecretsStore>>,
}

impl AppState {
    pub fn transient_secrets_for(
        &self,
        connection_key: &str,
    ) -> Option<crate::models::TransientSecrets> {
        self.transient_secrets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .get(connection_key)
            .cloned()
    }

    pub fn transient_secrets_version(&self, connection_key: &str) -> u64 {
        self.transient_secrets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .versions
            .get(connection_key)
            .copied()
            .unwrap_or(0)
    }

    pub fn merge_transient_secrets_if_unchanged(
        &self,
        connection_key: &str,
        expected_version: u64,
        incoming: &crate::models::TransientSecrets,
    ) {
        let mut store = self
            .transient_secrets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = store.versions.get(connection_key).copied().unwrap_or(0);
        if current != expected_version {
            return;
        }
        let mut merged = store
            .entries
            .get(connection_key)
            .cloned()
            .unwrap_or_default();
        merged.merge_from(incoming);
        if !merged.is_empty() {
            store.entries.insert(connection_key.to_string(), merged);
        }
    }

    pub fn clear_transient_secrets(&self, connection_key: &str) {
        let mut store = self
            .transient_secrets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        store.entries.remove(connection_key);
        let version = store
            .versions
            .entry(connection_key.to_string())
            .or_insert(0);
        *version = version.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::AppState;
    use crate::models::TransientSecrets;
    use crate::services::credential_store::SecretField;

    #[test]
    fn transient_secrets_merge_ignores_blanks_preserves_untouched_and_clears() {
        let state = AppState::default();
        assert_eq!(state.transient_secrets_for("conn-1"), None);

        // 空白输入不会写入空条目
        let blank = TransientSecrets {
            redis_auth: Some("   ".into()),
            ssh_password: Some("".into()),
            ssh_passphrase: None,
            sentinel_node_password: Some("\t\n".into()),
        };
        assert!(blank.is_empty());
        let v0 = state.transient_secrets_version("conn-1");
        state.merge_transient_secrets_if_unchanged("conn-1", v0, &blank);
        assert_eq!(state.transient_secrets_for("conn-1"), None);

        // 首次写入 redisAuth（保留有效密码前后空白）
        let first = TransientSecrets {
            redis_auth: Some(" secret-1 ".into()),
            ..Default::default()
        };
        state.merge_transient_secrets_if_unchanged("conn-1", v0, &first);
        let cached = state.transient_secrets_for("conn-1").unwrap();
        assert_eq!(cached.get(SecretField::RedisAuth), Some(" secret-1 "));
        assert_eq!(cached.get(SecretField::SshPassword), None);

        // 部分合并不会抹掉已缓存的其他字段，也不会被空白覆盖
        let partial = TransientSecrets {
            redis_auth: Some("   ".into()),
            ssh_password: Some("ssh-pass".into()),
            ..Default::default()
        };
        state.merge_transient_secrets_if_unchanged("conn-1", v0, &partial);
        let merged = state.transient_secrets_for("conn-1").unwrap();
        assert_eq!(merged.get(SecretField::RedisAuth), Some(" secret-1 "));
        assert_eq!(merged.get(SecretField::SshPassword), Some("ssh-pass"));

        // 同一字段传入新值会覆盖旧值，不影响其他连接
        let other = TransientSecrets {
            sentinel_node_password: Some("node-pass".into()),
            ..Default::default()
        };
        let other_v = state.transient_secrets_version("conn-2");
        state.merge_transient_secrets_if_unchanged("conn-2", other_v, &other);
        state.merge_transient_secrets_if_unchanged(
            "conn-1",
            v0,
            &TransientSecrets {
                redis_auth: Some("secret-2".into()),
                ..Default::default()
            },
        );
        let updated = state.transient_secrets_for("conn-1").unwrap();
        assert_eq!(updated.get(SecretField::RedisAuth), Some("secret-2"));
        assert_eq!(updated.get(SecretField::SshPassword), Some("ssh-pass"));

        // 清除只影响目标连接，且在途旧版本的写回会被丢弃
        state.clear_transient_secrets("conn-1");
        assert_eq!(state.transient_secrets_for("conn-1"), None);
        state.merge_transient_secrets_if_unchanged("conn-1", v0, &first);
        assert_eq!(state.transient_secrets_for("conn-1"), None);
        let v1 = state.transient_secrets_version("conn-1");
        assert_ne!(v1, v0);
        state.merge_transient_secrets_if_unchanged("conn-1", v1, &first);
        assert_eq!(
            state
                .transient_secrets_for("conn-1")
                .unwrap()
                .get(SecretField::RedisAuth),
            Some(" secret-1 ")
        );
        assert_eq!(
            state
                .transient_secrets_for("conn-2")
                .unwrap()
                .get(SecretField::SentinelNodePassword),
            Some("node-pass")
        );
    }
}

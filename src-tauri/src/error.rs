use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crate::error_codes::ErrorCode;
use crate::services::capabilities::{CapabilityId, CapabilityReason};

/// 错误句子里的一个参数。只有整数与字符串：前端按 code 把它们填进词典里的句子。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ErrorArg {
    Int(i64),
    Text(String),
}

impl From<&str> for ErrorArg {
    fn from(value: &str) -> Self {
        ErrorArg::Text(value.to_string())
    }
}

impl From<String> for ErrorArg {
    fn from(value: String) -> Self {
        ErrorArg::Text(value)
    }
}

impl From<&String> for ErrorArg {
    fn from(value: &String) -> Self {
        ErrorArg::Text(value.clone())
    }
}

macro_rules! int_arg {
    ($($ty:ty),*) => {$(
        impl From<$ty> for ErrorArg {
            fn from(value: $ty) -> Self {
                ErrorArg::Int(i64::try_from(value).unwrap_or(i64::MAX))
            }
        }
    )*};
}
int_arg!(u16, u32, u64, usize, i64);

/// 命名参数。键是 camelCase，形状按 code 登记在 `src/types/ipc.ts` 的 `ErrorArgsByCode`。
pub type ErrorArgs = BTreeMap<String, ErrorArg>;

/// `AppError` 落到前端的样子。界面上的句子由前端按 `code` 与 `args` 出，见
/// doc/backend/ipc-contract.md「错误」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppErrorPayload {
    pub code: String,
    /// 英文兜底：前端认不出 `code` 时才显示，日志里也用它。
    pub message: String,
    pub args: ErrorArgs,
    /// 服务端、redis-rs、ssh、rustls 的原文，不翻译。我们自己判出的原因不放这里，放 `code` 与 `args`。
    pub detail: Option<String>,
    /// 引起这个错误的错误（Stream 中途失败的那一块、挡住写法的能力）。前端把它渲染成 detail。
    pub cause: Option<Box<AppErrorPayload>>,
    pub recoverable: bool,
}

impl AppErrorPayload {
    /// 只留句子（`code` 与 `args`），去掉 `detail` 与 `cause`：进任务摘要的失败原因不回显外部原文。
    pub fn sentence_only(mut self) -> Self {
        self.detail = None;
        self.cause = None;
        self
    }
}

/// CLI 拒绝一条命令的理由。句子在前端词典（`redis.cli_command_rejected` 按 `rule` 取），
/// 规则与实测后果见 `cli::SessionStateRule`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliRejection {
    SessionState(crate::services::cli::SessionStateRule),
    /// 阻塞命令的超时为 0 或超过上限，载荷是上限。
    UnboundedBlock(std::time::Duration),
    /// `WAIT` / `WAITAOF` 只能在会话自己的连接上等，载荷是上限。
    SessionWait(std::time::Duration),
}

impl CliRejection {
    /// `args.rule` 的取值，前端按它选句子。
    pub fn rule(&self) -> &'static str {
        use crate::services::cli::SessionStateRule as Rule;
        match self {
            CliRejection::SessionState(Rule::DbSwitch) => "dbSwitch",
            CliRejection::SessionState(Rule::Transaction) => "transaction",
            CliRejection::SessionState(Rule::PubSub) => "pubSub",
            CliRejection::SessionState(Rule::Monitor) => "monitor",
            CliRejection::SessionState(Rule::Replication) => "replication",
            CliRejection::SessionState(Rule::Quit) => "quit",
            CliRejection::SessionState(Rule::ClientReply) => "clientReply",
            CliRejection::SessionState(Rule::Protocol) => "protocol",
            CliRejection::SessionState(Rule::Auth) => "auth",
            CliRejection::UnboundedBlock(_) => "unboundedBlock",
            CliRejection::SessionWait(_) => "sessionWait",
        }
    }

    fn limit(&self) -> Option<std::time::Duration> {
        match self {
            CliRejection::SessionState(_) => None,
            CliRejection::UnboundedBlock(limit) | CliRejection::SessionWait(limit) => Some(*limit),
        }
    }
}

/// 我们自己判出的错误：`code` 决定句子，`args` 填空。用 `AppError::coded` 起头。
#[derive(Debug, Clone, PartialEq)]
pub struct CodedError {
    pub code: ErrorCode,
    pub args: ErrorArgs,
    pub detail: Option<String>,
    pub cause: Option<Box<AppErrorPayload>>,
}

impl CodedError {
    pub fn arg(mut self, name: &str, value: impl Into<ErrorArg>) -> Self {
        self.args.insert(name.to_string(), value.into());
        self
    }

    /// 外部原文（服务端、库、系统调用的错误），不翻译。
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn cause(mut self, cause: &AppError) -> Self {
        self.cause = Some(Box::new(cause.payload()));
        self
    }
}

impl From<CodedError> for AppError {
    fn from(error: CodedError) -> Self {
        AppError::Coded(Box::new(error))
    }
}

#[derive(Debug, Error)]
pub enum AppError {
    /// 内部不变量（连接计划与配置对不上），detail 是英文的开发者说明。
    /// 用户填错配置走 `config.*`。
    #[error("Connection configuration is invalid")]
    ConnectionConfigInvalid(String),
    #[error("Redis connection failed")]
    RedisConnectionFailed(String),
    #[error("TLS connection failed")]
    RedisTlsFailed(String),
    #[error("Cluster connection failed")]
    RedisClusterFailed(String),
    #[error("Sentinel connection failed")]
    RedisSentinelFailed(String),
    #[error("Redis command failed")]
    RedisCommandFailed(String),
    /// 服务端的 `NOPERM`。和「不支持」分开说，因为两者的处理人不同：
    /// 不支持是换服务端或升级，没权限是找管理员改 ACL。
    #[error("Permission denied")]
    PermissionDenied {
        /// 被拒的命令名（大写）。认不出时为 `None`，见 `AppError::classify`。
        command: Option<String>,
        detail: String,
    },
    /// 能力不足：建连探测判定不可用（`capabilities::require`，带 `reason`），或运行时被服务端否定
    /// （`capabilities::degrade`，`reason` 为空、detail 是服务端原话）。
    #[error("Capability {capability:?} is not supported")]
    CapabilityUnsupported {
        capability: CapabilityId,
        reason: Option<CapabilityReason>,
        detail: Option<String>,
    },
    #[error("Connection not found")]
    ConnectionNotFound(String),
    #[error("Readonly connection rejected write command")]
    ReadonlyWriteRejected(String),
    /// CLI（及逐行走 CLI 的命令导入）里会波及同一会话上其他流量的命令。`command` 是给人看的
    /// 命令写法（大写）。与只读无关，可写会话同样拒绝，见 `cli::session_state_guard`、
    /// `cli::blocking_wait`。
    #[error("{command} was rejected in the CLI")]
    CliCommandRejected {
        command: String,
        reason: CliRejection,
    },
    #[error("Invalid command")]
    InvalidCommand(String),
    /// IPC 上的 key 名不是合法 base64（`redis_values::decode_key`）。前端的 bug，不是用户输错。
    #[error("Invalid key")]
    InvalidKey(String),
    #[error("Native operation failed")]
    NativeFailed(String),
    #[error("Task not found")]
    TaskNotFound(String),
    #[error("Task was cancelled")]
    TaskCancelled(String),
    #[error("Task failed")]
    TaskFailed(String),
    #[error("Task request is invalid")]
    TaskInvalidRequest(String),
    /// 其余我们自己判出的错误：配置校验、新建与克隆、Stream、格式化器、编解码器、连接存储……
    #[error("{}", .0.code.fallback())]
    Coded(Box<CodedError>),
}

impl AppError {
    /// 起一个按 code 出句子的错误：`AppError::coded(ErrorCode::X).arg("n", 3).into()`。
    pub fn coded(code: ErrorCode) -> CodedError {
        CodedError {
            code,
            args: ErrorArgs::new(),
            detail: None,
            cause: None,
        }
    }

    pub fn code(&self) -> ErrorCode {
        match self {
            AppError::ConnectionConfigInvalid(_) => ErrorCode::ConnectionConfigInvalid,
            AppError::RedisConnectionFailed(_) => ErrorCode::ConnectionFailed,
            AppError::RedisTlsFailed(_) => ErrorCode::TlsFailed,
            AppError::RedisClusterFailed(_) => ErrorCode::ClusterFailed,
            AppError::RedisSentinelFailed(_) => ErrorCode::SentinelFailed,
            AppError::RedisCommandFailed(_) => ErrorCode::CommandFailed,
            AppError::PermissionDenied { .. } => ErrorCode::PermissionDenied,
            AppError::CapabilityUnsupported { .. } => ErrorCode::CapabilityUnsupported,
            AppError::ConnectionNotFound(_) => ErrorCode::ConnectionNotFound,
            AppError::ReadonlyWriteRejected(_) => ErrorCode::ReadonlyWriteRejected,
            AppError::CliCommandRejected { .. } => ErrorCode::CliCommandRejected,
            AppError::InvalidCommand(_) => ErrorCode::InvalidCommand,
            AppError::InvalidKey(_) => ErrorCode::InvalidKey,
            AppError::NativeFailed(_) => ErrorCode::NativeFailed,
            AppError::TaskNotFound(_) => ErrorCode::TaskNotFound,
            AppError::TaskCancelled(_) => ErrorCode::TaskCancelled,
            AppError::TaskFailed(_) => ErrorCode::TaskFailed,
            AppError::TaskInvalidRequest(_) => ErrorCode::TaskInvalidRequest,
            AppError::Coded(error) => error.code,
        }
    }

    pub fn payload(&self) -> AppErrorPayload {
        let mut args = ErrorArgs::new();
        let mut cause = None;
        let detail = match self {
            AppError::ConnectionConfigInvalid(detail)
            | AppError::RedisConnectionFailed(detail)
            | AppError::RedisTlsFailed(detail)
            | AppError::RedisClusterFailed(detail)
            | AppError::RedisSentinelFailed(detail)
            | AppError::RedisCommandFailed(detail)
            | AppError::ConnectionNotFound(detail)
            | AppError::ReadonlyWriteRejected(detail)
            | AppError::InvalidCommand(detail)
            | AppError::InvalidKey(detail)
            | AppError::NativeFailed(detail)
            | AppError::TaskNotFound(detail)
            | AppError::TaskCancelled(detail)
            | AppError::TaskFailed(detail)
            | AppError::TaskInvalidRequest(detail) => Some(detail.clone()),
            AppError::PermissionDenied { command, detail } => {
                if let Some(command) = command {
                    args.insert("command".into(), command.into());
                }
                Some(detail.clone())
            }
            AppError::CapabilityUnsupported {
                capability,
                reason,
                detail,
            } => {
                args.insert("capability".into(), capability.as_str().into());
                if let Some(reason) = reason {
                    args.extend(reason.error_args());
                }
                detail.clone()
            }
            // detail 留空：句子里已经有命令名
            AppError::CliCommandRejected { command, reason } => {
                args.insert("command".into(), command.into());
                args.insert("rule".into(), reason.rule().into());
                if let Some(limit) = reason.limit() {
                    args.insert("limitSecs".into(), limit.as_secs().into());
                }
                None
            }
            AppError::Coded(error) => {
                args = error.args.clone();
                cause = error.cause.clone();
                error.detail.clone()
            }
        };
        let code = self.code();
        AppErrorPayload {
            code: code.as_str().into(),
            message: code.fallback().into(),
            args,
            detail,
            cause,
            recoverable: true,
        }
    }
}

impl serde::Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.payload().serialize(serializer)
    }
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    /// 一条命令的失败。权限拒绝单独成类，其余照旧是 `RedisCommandFailed`。
    pub fn from_redis(command: &str, error: &redis::RedisError) -> AppError {
        let noperm = error.kind() == redis::ErrorKind::Server(redis::ServerErrorKind::NoPerm);
        Self::classify(command, noperm, error.to_string())
    }

    /// pipeline 里坏掉的那一格。
    pub fn from_server_error(command: &str, error: &redis::ServerError) -> AppError {
        let noperm = error.kind() == Some(redis::ServerErrorKind::NoPerm);
        Self::classify(command, noperm, error.to_string())
    }

    /// 权限拒绝有三种形状（e2e 实测，`tests/redis_capabilities.rs`）：
    ///
    /// | 场景 | 回复 |
    /// |---|---|
    /// | 直接调用，6 / 7 / Valkey | `NOPERM … run the 'expire' command …` |
    /// | 脚本内，Redis 7 / Valkey | `ERR ACL failure in script: … run the 'set' command …` |
    /// | 脚本内，Redis 6 | `ERR Error running script … can't run this command or subcommand`（没有命令名） |
    ///
    /// 后两种错误码是 `ERR`，只能按正文认。
    fn classify(command: &str, noperm: bool, detail: String) -> AppError {
        let in_script = detail.contains("ACL failure in script")
            || detail.contains("can't run this command or subcommand");
        if !noperm && !in_script {
            return AppError::RedisCommandFailed(detail);
        }
        // 脚本里被拒的是脚本调用的那条，不是 EVAL —— 认不出来就不点名，免得把人引向 EVAL
        let named = denied_command(&detail).or((!in_script).then_some(command));
        AppError::PermissionDenied {
            command: named.map(str::to_ascii_uppercase),
            detail,
        }
    }
}

/// 从权限拒绝的正文里取被拒的命令名：各版本都写成 `run the '…' command`。
/// 访问 key / channel 被拒、Redis 6 的脚本内拒绝没有命令名，返回 `None`。
fn denied_command(detail: &str) -> Option<&str> {
    let rest = &detail[detail.find("run the '")? + "run the '".len()..];
    let name = &rest[..rest.find('\'')?];
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coded_errors_carry_code_args_detail_and_an_english_fallback() {
        let payload: AppErrorPayload = AppError::from(
            AppError::coded(ErrorCode::SshConnectFailed)
                .arg("host", "bastion")
                .arg("port", 22_u16)
                .detail("Connection refused (os error 111)"),
        )
        .payload();

        assert_eq!(payload.code, "ssh.connect_failed");
        assert_eq!(payload.message, "Failed to connect to the SSH server");
        assert_eq!(payload.args.get("host"), Some(&ErrorArg::from("bastion")));
        assert_eq!(payload.args.get("port"), Some(&ErrorArg::Int(22)));
        assert_eq!(
            payload.detail.as_deref(),
            Some("Connection refused (os error 111)")
        );
        assert!(payload.recoverable);

        // args 是平铺的对象，数字就是 JSON 数字
        assert_eq!(
            serde_json::to_value(&payload).unwrap(),
            serde_json::json!({
                "code": "ssh.connect_failed",
                "message": "Failed to connect to the SSH server",
                "args": { "host": "bastion", "port": 22 },
                "detail": "Connection refused (os error 111)",
                "cause": null,
                "recoverable": true
            })
        );
    }

    #[test]
    fn backend_messages_are_english() {
        for code in ErrorCode::ALL {
            assert!(
                code.fallback().is_ascii(),
                "{} has a non-English fallback",
                code.as_str()
            );
        }
    }

    #[test]
    fn a_cause_is_carried_as_a_nested_payload() {
        let cause = AppError::RedisCommandFailed("timed out".into());
        let payload = AppError::from(
            AppError::coded(ErrorCode::StreamDeletePartial)
                .arg("deleted", 1_000_u64)
                .cause(&cause),
        )
        .payload();
        assert_eq!(payload.detail, None);
        let nested = payload.cause.expect("cause");
        assert_eq!(nested.code, "redis.command_failed");
        assert_eq!(nested.detail.as_deref(), Some("timed out"));
    }

    fn server_error(line: &str) -> redis::ServerError {
        match redis::parse_redis_value(format!("-{line}\r\n").as_bytes()).unwrap() {
            redis::Value::ServerError(error) => error,
            other => panic!("expected a server error, got {other:?}"),
        }
    }

    fn command_arg(payload: &AppErrorPayload) -> Option<&ErrorArg> {
        payload.args.get("command")
    }

    #[test]
    fn noperm_is_its_own_error_and_names_the_rejected_command() {
        let error = AppError::from_server_error(
            "EXPIRE",
            &server_error("NOPERM User viewer has no permissions to run the 'expire' command"),
        );
        let payload = error.payload();
        assert_eq!(payload.code, "redis.permission_denied");
        assert_eq!(command_arg(&payload), Some(&ErrorArg::from("EXPIRE")));

        // 以下样本取自真实服务端（redis:7-alpine、redis:6-alpine）。
        // 脚本里被拒的是脚本调用的那条命令，不是 EVAL；错误码是 ERR，只能按正文认
        let in_script = AppError::from_server_error(
            "EVAL",
            &server_error(
                "ERR ACL failure in script: User probe has no permissions to run the 'set' command script: 219bb33e7c6773035c720850383aa2ebb63d9904, on @user_script:1.",
            ),
        );
        assert_eq!(
            command_arg(&in_script.payload()),
            Some(&ErrorArg::from("SET"))
        );

        // Redis 6 的脚本内拒绝没有命令名：不点名，也不能错点成 EVAL
        let redis6 = AppError::from_server_error(
            "EVAL",
            &server_error(
                "ERR Error running script (call to f_219bb33e7c6773035c720850383aa2ebb63d9904): @user_script:1: @user_script: 1: The user executing the script can't run this command or subcommand",
            ),
        );
        assert!(matches!(
            redis6,
            AppError::PermissionDenied { command: None, .. }
        ));
        assert_eq!(command_arg(&redis6.payload()), None);

        // 被拒的是 key 而不是命令时，退回到发出去的那条
        let key_denied = AppError::from_server_error(
            "get",
            &server_error("NOPERM No permissions to access a key"),
        );
        assert_eq!(
            command_arg(&key_denied.payload()),
            Some(&ErrorArg::from("GET"))
        );
    }

    #[test]
    fn cli_rejections_carry_the_rule_and_the_limit() {
        use crate::services::cli::SessionStateRule;
        let payload = AppError::CliCommandRejected {
            command: "SELECT".into(),
            reason: CliRejection::SessionState(SessionStateRule::DbSwitch),
        }
        .payload();
        assert_eq!(payload.code, "redis.cli_command_rejected");
        assert_eq!(command_arg(&payload), Some(&ErrorArg::from("SELECT")));
        assert_eq!(payload.args.get("rule"), Some(&ErrorArg::from("dbSwitch")));
        assert_eq!(payload.args.get("limitSecs"), None);
        // 句子里已经有命令名，detail 再挂一个就重复了
        assert_eq!(payload.detail, None);
        assert!(payload.recoverable);

        let blocking = AppError::CliCommandRejected {
            command: "BLPOP".into(),
            reason: CliRejection::UnboundedBlock(std::time::Duration::from_secs(300)),
        }
        .payload();
        assert_eq!(
            blocking.args.get("rule"),
            Some(&ErrorArg::from("unboundedBlock"))
        );
        assert_eq!(blocking.args.get("limitSecs"), Some(&ErrorArg::Int(300)));
    }

    #[test]
    fn other_server_errors_stay_command_failures() {
        let error = AppError::from_server_error("SET", &server_error("ERR syntax error"));
        assert!(
            matches!(error, AppError::RedisCommandFailed(detail) if detail.contains("syntax error"))
        );
    }
}

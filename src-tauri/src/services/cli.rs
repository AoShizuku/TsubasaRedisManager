use crate::error::{AppError, AppResult};
use std::time::Duration;

pub fn parse_cli(command_line: &str) -> AppResult<Vec<String>> {
    let args =
        shell_words::split(command_line).map_err(|e| AppError::InvalidCommand(e.to_string()))?;
    if args.is_empty() {
        return Err(AppError::InvalidCommand("empty command".into()));
    }
    Ok(args)
}

/// CLI 拒绝执行的命令，以及拒绝的理由。
///
/// CLI 与功能路径共用会话的 executor（一条多路复用连接），所以凡是改「这条连接的状态」的命令，
/// 都会波及同一会话上的标签页与任务。下面每一类都是 e2e 实测出来的后果，不是推断：
///
/// - `DbSwitch`：`SELECT`、`RESET`（6.2+，重置时把 db 切回 0）。侧栏还按原来的 db 记账，
///   之后的读写却落在别的库。`SWAPDB` / `MOVE` 动的是数据，连接的 db 不变；脚本里的 `SELECT`
///   只影响脚本自身（Redis 2.8.12 起）。
/// - `Transaction`：`MULTI` 之后功能路径的命令全被排进事务队列——写入回 `QUEUED` 却**报成功**，
///   读到的值是字符串 `QUEUED`。`WATCH` 本身无害，但离开 `MULTI` 没有用处，
///   一起拒掉没有代价，也免得残留的 WATCH 让日后的原子 pipeline 在 EXEC 时落空。
/// - `PubSub` / `Monitor`：连接进入推送模式，之后功能路径的命令全被服务端拒绝。
/// - `Replication`：`SYNC` / `PSYNC` 把连接变成复制流，同理。
/// - `Quit`：服务端关掉这条共用连接，正在飞的那条功能路径命令失败（之后 `ConnectionManager` 会重连）。
/// - `ClientReply`：`CLIENT REPLY OFF` 让之后每条命令都挂到响应超时；`SKIP` 让回包整体错一位，
///   同样一直超时，直到连接重建。`CLIENT REPLY ON` 是空操作，放行。
/// - `Protocol`：`HELLO 3` 切到 RESP3 后 `INFO` 回的是 verbatim string，侧栏的库 key 数与
///   内存读数悄悄变空。只发 `HELLO` 或 `HELLO 2` 是查询，放行。
/// - `Auth`：`AUTH` / `HELLO … AUTH` 把整个会话换成另一个 ACL 用户；断线重连时 `ConnectionManager`
///   又用会话快照里的凭据认证，身份会在一次网络抖动后悄悄换回去。
///
/// 实测无害、放行的：`CLIENT SETNAME` / `NO-EVICT` / `NO-TOUCH` / `TRACKING`（RESP2 下 TRACKING
/// 必须 REDIRECT 到别的连接）、集群的 `READONLY` / `READWRITE`。
///
/// 阻塞命令不在这里，见 `blocking_wait`。见 doc/backend/sessions.md「CLI 不能改会话的连接状态」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStateRule {
    DbSwitch,
    Transaction,
    PubSub,
    Monitor,
    Replication,
    Quit,
    ClientReply,
    Protocol,
    Auth,
}

/// 只看命令名就能定的那几类，大写。
const SESSION_STATE_COMMANDS: &[(&str, SessionStateRule)] = &[
    ("SELECT", SessionStateRule::DbSwitch),
    ("RESET", SessionStateRule::DbSwitch),
    ("MULTI", SessionStateRule::Transaction),
    ("WATCH", SessionStateRule::Transaction),
    ("SUBSCRIBE", SessionStateRule::PubSub),
    ("PSUBSCRIBE", SessionStateRule::PubSub),
    ("SSUBSCRIBE", SessionStateRule::PubSub),
    ("MONITOR", SessionStateRule::Monitor),
    ("SYNC", SessionStateRule::Replication),
    ("PSYNC", SessionStateRule::Replication),
    ("QUIT", SessionStateRule::Quit),
    ("AUTH", SessionStateRule::Auth),
];

/// 被拒的命令：`display` 是给人看的命令写法（`CLIENT REPLY OFF`、`HELLO 3`），大写。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStateGuard {
    pub display: String,
    pub rule: SessionStateRule,
}

/// 这条命令会改会话的连接状态时返回拒绝理由。大小写不敏感，要看子命令与参数的
/// （`CLIENT REPLY`、`HELLO`）在这里拆开判。
pub fn session_state_guard(args: &[String]) -> Option<SessionStateGuard> {
    let name = args.first()?.to_ascii_uppercase();
    if let Some((_, rule)) = SESSION_STATE_COMMANDS.iter().find(|(n, _)| *n == name) {
        return Some(SessionStateGuard {
            display: name,
            rule: *rule,
        });
    }
    match name.as_str() {
        "CLIENT" => {
            let sub = args.get(1)?;
            if !sub.eq_ignore_ascii_case("REPLY") {
                return None;
            }
            let mode = args.get(2).map(|m| m.to_ascii_uppercase());
            match mode.as_deref() {
                Some("OFF") | Some("SKIP") => Some(SessionStateGuard {
                    display: format!("CLIENT REPLY {}", mode.unwrap()),
                    rule: SessionStateRule::ClientReply,
                }),
                _ => None,
            }
        }
        "HELLO" => hello_guard(args),
        _ => None,
    }
}

/// `HELLO [protover [AUTH username password] [SETNAME clientname]]`。
/// AUTH 先判：`HELLO 2 AUTH …` 协议没变，但身份变了。
fn hello_guard(args: &[String]) -> Option<SessionStateGuard> {
    if args
        .iter()
        .skip(2)
        .any(|arg| arg.eq_ignore_ascii_case("AUTH"))
    {
        return Some(SessionStateGuard {
            display: "HELLO … AUTH".into(),
            rule: SessionStateRule::Auth,
        });
    }
    let protover = args.get(1)?;
    if protover.trim() == "2" {
        return None;
    }
    Some(SessionStateGuard {
        display: format!("HELLO {protover}"),
        rule: SessionStateRule::Protocol,
    })
}

/// CLI 里允许的最长阻塞。CLI 没有取消按钮，等待期间这个标签页发不了下一条命令。
pub const CLI_BLOCKING_MAX: Duration = Duration::from_secs(300);

/// `WAIT` / `WAITAOF` 在会话自己的连接上等的上限，必须小于 `REDIS_RESPONSE_TIMEOUT`：
/// 等待期间这条共用连接上的其他命令都排在它后面，超过响应超时就会和 BLPOP 一样把会话拖死。
pub const CLI_SESSION_WAIT_MAX: Duration = Duration::from_secs(10);

/// 阻塞命令怎么执行。
#[derive(Debug, Clone, PartialEq)]
pub enum BlockingWait {
    /// 在专用连接上执行，响应预算是 `block` 再加一个常规的响应超时——服务端总是先于
    /// 客户端超时回 nil，客户端不会在服务端已经弹出元素之后才放弃（那样元素就丢了）。
    Dedicated { block: Duration },
    /// `WAIT` / `WAITAOF` 等的是**本连接**之前的写入被复制，换到专用连接上就没有意义了，
    /// 只能留在会话上；超时有界且短于响应超时时放行。
    OnSession,
    /// 无限等待（超时为 0）或超过 `CLI_BLOCKING_MAX`，拒绝。
    Rejected { display: String },
    /// `WAIT` / `WAITAOF` 的超时为 0 或超过 `CLI_SESSION_WAIT_MAX`，拒绝。
    SessionWaitRejected { display: String },
}

/// 会让服务端把连接挂起等待的命令。
///
/// 在共用连接上，客户端超时只是不再等回包，服务端那条连接仍然阻塞着，之后功能路径的
/// 每条命令都排在它后面一直超时（e2e 实测 `BLPOP q 0`），所以这些命令换专用连接执行。
///
/// 超时读不出来（不是数字）时按上限给预算：服务端会当场报语法错误，预算用不上。
pub fn blocking_wait(args: &[String]) -> Option<BlockingWait> {
    let name = args.first()?.to_ascii_uppercase();
    let timeout = match name.as_str() {
        // 秒，最后一个参数（小数可用，6.0+）
        "BLPOP" | "BRPOP" | "BZPOPMIN" | "BZPOPMAX" | "BRPOPLPUSH" | "BLMOVE" => {
            seconds(args.last()?)
        }
        // 秒，紧跟命令名
        "BLMPOP" | "BZMPOP" => seconds(args.get(1)?),
        // 毫秒，`BLOCK` 选项；没有它就不阻塞。只在 STREAMS 之前找，之后全是 key 与 ID
        "XREAD" | "XREADGROUP" => {
            let options = args
                .iter()
                .skip(1)
                .take_while(|arg| !arg.eq_ignore_ascii_case("STREAMS"))
                .collect::<Vec<_>>();
            let position = options
                .iter()
                .position(|arg| arg.eq_ignore_ascii_case("BLOCK"))?;
            millis(options.get(position + 1)?)
        }
        "WAIT" => return Some(session_wait(&name, millis(args.get(2)?))),
        "WAITAOF" => return Some(session_wait(&name, millis(args.get(3)?))),
        _ => return None,
    };
    Some(match timeout {
        Some(block) if block.is_zero() || block > CLI_BLOCKING_MAX => {
            BlockingWait::Rejected { display: name }
        }
        Some(block) => BlockingWait::Dedicated { block },
        None => BlockingWait::Dedicated {
            block: CLI_BLOCKING_MAX,
        },
    })
}

fn session_wait(name: &str, timeout: Option<Duration>) -> BlockingWait {
    match timeout {
        // 读不出来的交给服务端报错，不会阻塞
        None => BlockingWait::OnSession,
        Some(wait) if wait.is_zero() || wait > CLI_SESSION_WAIT_MAX => {
            BlockingWait::SessionWaitRejected {
                display: name.into(),
            }
        }
        Some(_) => BlockingWait::OnSession,
    }
}

fn seconds(arg: &str) -> Option<Duration> {
    let value = arg.trim().parse::<f64>().ok()?;
    if !value.is_finite() {
        // `inf` 之类的当作超过上限
        return Some(Duration::MAX);
    }
    // 负数服务端会报错，按上限给预算即可
    Duration::try_from_secs_f64(value).ok()
}

fn millis(arg: &str) -> Option<Duration> {
    arg.trim().parse::<u64>().ok().map(Duration::from_millis)
}

#[cfg(test)]
mod tests {
    use super::{
        blocking_wait, parse_cli, session_state_guard, BlockingWait, SessionStateRule,
        CLI_BLOCKING_MAX,
    };
    use std::time::Duration;

    fn args(line: &str) -> Vec<String> {
        parse_cli(line).unwrap()
    }

    fn guard(line: &str) -> Option<(String, SessionStateRule)> {
        session_state_guard(&args(line)).map(|g| (g.display, g.rule))
    }

    #[test]
    fn parses_quoted_values() {
        let parsed = parse_cli(r#"set user:1 "hello world""#).unwrap();
        assert_eq!(parsed, vec!["set", "user:1", "hello world"]);
    }

    #[test]
    fn rejects_empty_command() {
        let err = parse_cli("   ").unwrap_err();
        assert_eq!(err.payload().code, "redis.invalid_command");
    }

    #[test]
    fn session_state_commands_match_case_insensitively() {
        for (line, display, rule) in [
            ("SELECT 1", "SELECT", SessionStateRule::DbSwitch),
            ("sElEcT 1", "SELECT", SessionStateRule::DbSwitch),
            ("reset", "RESET", SessionStateRule::DbSwitch),
            // 引号包起来的命令名经 parse_cli 去掉引号之后同样认得出
            (r#""select" 3"#, "SELECT", SessionStateRule::DbSwitch),
            ("multi", "MULTI", SessionStateRule::Transaction),
            ("watch k", "WATCH", SessionStateRule::Transaction),
            ("subscribe ch", "SUBSCRIBE", SessionStateRule::PubSub),
            ("PSubscribe c*", "PSUBSCRIBE", SessionStateRule::PubSub),
            ("ssubscribe ch", "SSUBSCRIBE", SessionStateRule::PubSub),
            ("monitor", "MONITOR", SessionStateRule::Monitor),
            ("sync", "SYNC", SessionStateRule::Replication),
            ("psync ? -1", "PSYNC", SessionStateRule::Replication),
            ("quit", "QUIT", SessionStateRule::Quit),
            ("auth secret", "AUTH", SessionStateRule::Auth),
            ("auth user secret", "AUTH", SessionStateRule::Auth),
        ] {
            assert_eq!(guard(line), Some((display.into(), rule)), "{line}");
        }
    }

    #[test]
    fn client_reply_is_rejected_only_when_it_silences_the_connection() {
        assert_eq!(
            guard("client reply off"),
            Some(("CLIENT REPLY OFF".into(), SessionStateRule::ClientReply))
        );
        assert_eq!(
            guard("CLIENT Reply Skip"),
            Some(("CLIENT REPLY SKIP".into(), SessionStateRule::ClientReply))
        );
        for line in [
            "client reply on",
            "client reply",
            "client setname x",
            "client no-evict on",
            "client no-touch on",
            "client tracking on redirect 7",
            "client list",
            "client",
        ] {
            assert_eq!(guard(line), None, "{line}");
        }
    }

    #[test]
    fn hello_is_rejected_when_it_changes_protocol_or_identity() {
        assert_eq!(
            guard("hello 3"),
            Some(("HELLO 3".into(), SessionStateRule::Protocol))
        );
        assert_eq!(
            guard("HELLO 2 AUTH user pass"),
            Some(("HELLO … AUTH".into(), SessionStateRule::Auth))
        );
        assert_eq!(
            guard("hello 3 auth user pass setname x"),
            Some(("HELLO … AUTH".into(), SessionStateRule::Auth))
        );
        for line in ["hello", "HELLO 2", "hello 2 setname x"] {
            assert_eq!(guard(line), None, "{line}");
        }
    }

    #[test]
    fn other_commands_pass_the_session_state_guard() {
        // 前缀相同也不能误判；动数据而不动连接状态的放行
        for line in [
            "SWAPDB 0 1",
            "MOVE k 1",
            "GET k",
            "SELECTX",
            "RESETSTAT",
            "MULTIX",
            "EXEC",
            "DISCARD",
            "UNWATCH",
            "UNSUBSCRIBE",
            "PUBLISH ch m",
            "EVAL \"return 1\" 0",
            "READONLY",
            "READWRITE",
        ] {
            assert_eq!(guard(line), None, "{line}");
        }
    }

    fn wait(line: &str) -> Option<BlockingWait> {
        blocking_wait(&args(line))
    }

    #[test]
    fn list_and_zset_pops_block_for_their_last_or_first_argument_in_seconds() {
        for (line, block) in [
            ("BLPOP a b 5", Duration::from_secs(5)),
            ("brpop a 0.5", Duration::from_millis(500)),
            ("BZPOPMIN z 2", Duration::from_secs(2)),
            ("BZPOPMAX z 2", Duration::from_secs(2)),
            ("BRPOPLPUSH a b 3", Duration::from_secs(3)),
            ("blmove a b left right 4", Duration::from_secs(4)),
            ("BLMPOP 6 2 a b LEFT COUNT 2", Duration::from_secs(6)),
            ("bzmpop 7 1 z MIN", Duration::from_secs(7)),
        ] {
            assert_eq!(
                wait(line),
                Some(BlockingWait::Dedicated { block }),
                "{line}"
            );
        }
    }

    #[test]
    fn unbounded_or_too_long_blocks_are_rejected() {
        for line in [
            "BLPOP a 0",
            "blmpop 0 1 a LEFT",
            "XREAD BLOCK 0 STREAMS s $",
            "BLPOP a 301",
            "BLPOP a inf",
        ] {
            assert!(
                matches!(wait(line), Some(BlockingWait::Rejected { .. })),
                "{line}"
            );
        }
    }

    #[test]
    fn stream_reads_block_only_with_a_block_option_before_streams() {
        assert_eq!(
            wait("xread count 10 block 1500 streams s $"),
            Some(BlockingWait::Dedicated {
                block: Duration::from_millis(1500)
            })
        );
        assert_eq!(
            wait("XREADGROUP GROUP g c BLOCK 200 NOACK STREAMS s >"),
            Some(BlockingWait::Dedicated {
                block: Duration::from_millis(200)
            })
        );
        // 没有 BLOCK 就不阻塞；STREAMS 之后叫 BLOCK 的是 key，不是选项
        assert_eq!(wait("XREAD STREAMS s 0"), None);
        assert_eq!(wait("XREAD STREAMS BLOCK 5 0 0"), None);
    }

    #[test]
    fn unreadable_timeouts_get_the_full_budget_and_are_left_to_the_server() {
        assert_eq!(
            wait("BLPOP a soon"),
            Some(BlockingWait::Dedicated {
                block: CLI_BLOCKING_MAX
            })
        );
        assert_eq!(
            wait("BLPOP a -1"),
            Some(BlockingWait::Dedicated {
                block: CLI_BLOCKING_MAX
            })
        );
    }

    #[test]
    fn wait_stays_on_the_session_only_when_short_and_bounded() {
        assert_eq!(wait("WAIT 1 500"), Some(BlockingWait::OnSession));
        assert_eq!(wait("WAITAOF 1 0 1000"), Some(BlockingWait::OnSession));
        for line in ["WAIT 1 0", "wait 1 10001", "WAITAOF 0 1 0"] {
            assert!(
                matches!(wait(line), Some(BlockingWait::SessionWaitRejected { .. })),
                "{line}"
            );
        }
    }

    #[test]
    fn ordinary_commands_do_not_block() {
        for line in [
            "GET k",
            "LPOP a",
            "XRANGE s - +",
            "ZPOPMIN z",
            "LMPOP 1 a LEFT",
        ] {
            assert_eq!(wait(line), None, "{line}");
        }
    }
}

use crate::error::{AppError, AppResult};

pub fn parse_cli(command_line: &str) -> AppResult<Vec<String>> {
    let args =
        shell_words::split(command_line).map_err(|e| AppError::InvalidCommand(e.to_string()))?;
    if args.is_empty() {
        return Err(AppError::InvalidCommand("empty command".into()));
    }
    Ok(args)
}

/// 会改变「连接当前 DB」的命令。会话是 DB 级的，CLI 与功能路径共用会话的 executor，
/// 这些命令一旦放行，侧栏还显示原来的 db，之后打开的 key、保存的值却落在别的库，
/// 直到连接重建。所以不论会话是否只读一律拒绝。见 doc/backend/sessions.md「CLI 不能切库」。
///
/// - `SELECT`：切库本身。
/// - `RESET`（6.2+）：把连接整个重置，其中包括切回 db0（e2e 实测：db1 会话 `RESET`
///   之后的写入落在 db0）。
///
/// 不在这里的：`SWAPDB` / `MOVE` 动的是数据，连接的 db 不变；脚本里的 `SELECT`
/// 只影响脚本自身，不改调用方的 db（Redis 2.8.12 起，Redis 7 上实测）。
const DB_SWITCH_COMMANDS: &[&str] = &["SELECT", "RESET"];

/// 命令名会让整个会话换库时返回它的大写形式，大小写不敏感。
pub fn db_switch_command(command: &str) -> Option<&'static str> {
    DB_SWITCH_COMMANDS
        .iter()
        .copied()
        .find(|name| name.eq_ignore_ascii_case(command))
}

#[cfg(test)]
mod tests {
    use super::{db_switch_command, parse_cli};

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
    fn db_switch_commands_match_case_insensitively() {
        for name in ["SELECT", "select", "Select", "sElEcT"] {
            assert_eq!(db_switch_command(name), Some("SELECT"), "{name}");
        }
        for name in ["RESET", "reset", "Reset"] {
            assert_eq!(db_switch_command(name), Some("RESET"), "{name}");
        }
        // 引号包起来的命令名经 parse_cli 去掉引号之后同样认得出
        let quoted = parse_cli(r#""select" 3"#).unwrap();
        assert_eq!(db_switch_command(&quoted[0]), Some("SELECT"));
    }

    #[test]
    fn other_commands_do_not_count_as_db_switches() {
        // SWAPDB / MOVE 动的是数据，不是连接的 db；前缀相同也不能误判
        for name in [
            "SWAPDB",
            "MOVE",
            "GET",
            "SET",
            "SELECTX",
            "SELEC",
            "RESETSTAT",
            "HELLO",
            "AUTH",
            "MULTI",
            "EVAL",
            "",
        ] {
            assert_eq!(db_switch_command(name), None, "{name}");
        }
    }
}

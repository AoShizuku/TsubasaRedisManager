use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{TtlCondition, TtlMode};
use crate::services::connection::writable_runtime;
use crate::state::AppState;

/* ── key 级写操作 ─────────────────────────────────────── */

/// 三种模式各自对应的命令名。`TtlMode` 的定义在 `models.rs` —— 它是 IPC 契约类型。
pub fn ttl_command_name(mode: TtlMode) -> &'static str {
    match mode {
        TtlMode::Persist => "PERSIST",
        TtlMode::Relative => "EXPIRE",
        TtlMode::Absolute => "EXPIREAT",
    }
}

/// 拼一条 TTL 命令。
///
/// 单 key（`set_key_ttl`）与批量（`task::batch::run_batch_ttl_task`）共用这一份 ——
/// 两边各拼一份的话，条件 flag 的位置、缺值的报错、`PERSIST` 不带参数这些
/// 细节迟早会漂开。
pub fn build_ttl_command(
    mode: TtlMode,
    key: &[u8],
    value: Option<i64>,
    condition: Option<TtlCondition>,
) -> AppResult<redis::Cmd> {
    let mut command = redis::cmd(ttl_command_name(mode));
    command.arg(key);

    if matches!(mode, TtlMode::Persist) {
        // PERSIST 没有条件 flag。前端选「不过期」时条件区整块禁用，
        // 这里是同一条规则的后端一侧。
        if condition.is_some() {
            return Err(AppError::InvalidCommand(
                "PERSIST does not take a condition".into(),
            ));
        }
        return Ok(command);
    }

    let value = value
        .ok_or_else(|| AppError::InvalidCommand("A TTL value is required for this mode".into()))?;
    command.arg(value);

    if let Some(condition) = condition {
        command.arg(match condition {
            TtlCondition::Nx => "NX",
            TtlCondition::Xx => "XX",
            TtlCondition::Gt => "GT",
            TtlCondition::Lt => "LT",
        });
    }
    Ok(command)
}

pub async fn set_key_ttl(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    mode: TtlMode,
    value: Option<i64>,
) -> AppResult<()> {
    let key = key.as_ref();
    let command = build_ttl_command(mode, key, value, None)?;
    let runtime = writable_runtime(state, connection_id, ttl_command_name(mode)).await?;
    let mut executor = runtime.executor.lock().await;
    executor.query_raw(command).await?;
    Ok(())
}

pub async fn rename_key(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    new_key: impl AsRef<[u8]>,
) -> AppResult<()> {
    let key = key.as_ref();
    let new_key = new_key.as_ref();
    if new_key.is_empty() {
        return Err(AppError::coded(ErrorCode::KeyNameEmpty).into());
    }
    let runtime = writable_runtime(state, connection_id, "RENAME").await?;
    let mut executor = runtime.executor.lock().await;
    let mut command = redis::cmd("RENAME");
    command.arg(key).arg(new_key);
    executor.query_raw(command).await?;
    Ok(())
}

pub async fn delete_keys<K: AsRef<[u8]>>(
    state: &AppState,
    connection_id: &str,
    keys: &[K],
) -> AppResult<u64> {
    if keys.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "DEL").await?;
    let mut executor = runtime.executor.lock().await;

    // 集群下多个 key 可能跨槽位，DEL 不能一条打包发；逐条发是唯一安全的做法。
    if executor.is_cluster() && keys.len() > 1 {
        let mut deleted = 0;
        for key in keys {
            let mut command = redis::cmd("DEL");
            command.arg(key.as_ref());
            let value = executor.query_raw(command).await?;
            deleted +=
                crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0);
        }
        return Ok(deleted);
    }

    let mut command = redis::cmd("DEL");
    for key in keys {
        command.arg(key.as_ref());
    }
    let value = executor.query_raw(command).await?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::values::test_support::packed;

    /* ── TTL 命令 ─────────────────────────────────────── */

    #[test]
    fn each_ttl_mode_maps_to_its_own_command() {
        assert!(
            packed(&build_ttl_command(TtlMode::Persist, b"user:1", None, None).unwrap())
                .contains("PERSIST")
        );
        assert!(packed(
            &build_ttl_command(TtlMode::Relative, b"user:1", Some(86400), None).unwrap()
        )
        .contains("EXPIRE"));
        assert!(packed(
            &build_ttl_command(TtlMode::Absolute, b"user:1", Some(1_700_000_000), None).unwrap()
        )
        .contains("EXPIREAT"));
    }

    #[test]
    fn persist_takes_no_value_and_relative_modes_require_one() {
        // PERSIST 只有 key，多带一个数字会变成一条不同的命令
        let persist =
            packed(&build_ttl_command(TtlMode::Persist, b"user:1", Some(60), None).unwrap());
        assert!(!persist.contains("60"));

        assert!(build_ttl_command(TtlMode::Relative, b"user:1", None, None).is_err());
        assert!(build_ttl_command(TtlMode::Absolute, b"user:1", None, None).is_err());
    }

    #[test]
    fn conditions_go_after_the_value_and_persist_refuses_them() {
        let command = build_ttl_command(
            TtlMode::Relative,
            b"user:1",
            Some(86400),
            Some(TtlCondition::Nx),
        )
        .unwrap();
        let text = packed(&command);
        let expire = text.find("EXPIRE").expect("EXPIRE");
        let value = text.find("86400").expect("86400");
        let flag = text.find("NX").expect("NX");
        assert!(
            expire < value && value < flag,
            "wrong argument order: {text:?}"
        );

        for (condition, token) in [
            (TtlCondition::Xx, "XX"),
            (TtlCondition::Gt, "GT"),
            (TtlCondition::Lt, "LT"),
        ] {
            let command = build_ttl_command(
                TtlMode::Absolute,
                b"user:1",
                Some(1_700_000_000),
                Some(condition),
            )
            .unwrap();
            assert!(packed(&command).contains(token));
        }

        // PERSIST 没有条件 flag —— 界面上选「不过期」时条件区整块禁用，
        // 这里是同一条规则的后端一侧
        assert!(
            build_ttl_command(TtlMode::Persist, b"user:1", None, Some(TtlCondition::Nx)).is_err()
        );
    }
}

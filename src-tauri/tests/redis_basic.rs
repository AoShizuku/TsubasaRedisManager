use serial_test::serial;
use tsubasa_redis_manager_lib::error::AppError;
use tsubasa_redis_manager_lib::models::{ConnectionConfig, RedisValue};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::values::{
    delete_keys, get_string_value, set_string_value,
};
use tsubasa_redis_manager_lib::state::AppState;

fn redis_host() -> String {
    std::env::var("TEST_REDIS_HOST").unwrap_or_else(|_| "127.0.0.1".into())
}

fn redis_port() -> u16 {
    std::env::var("TEST_REDIS_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(6379)
}

fn config(readonly: bool) -> ConnectionConfig {
    ConnectionConfig {
        host: redis_host(),
        port: redis_port(),
        auth: None,
        username: None,
        db: None,
        name: Some("integration-test".into()),
        separator: Some(":".into()),
        connection_read_only: Some(readonly),
        cluster: None,
        ssl_options: None,
        ssh_options: None,
        sentinel_options: None,
    }
}

#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn open_connection_succeeds() {
    let state = AppState::default();

    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");

    assert!(!opened.connection_id.is_empty());
    assert_eq!(opened.connection_name, "integration-test");

    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");
}

#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn execute_cli_ping_succeeds() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");

    let result = execute_cli(&state, &opened.connection_id, "ping")
        .await
        .expect("ping should execute");

    assert_eq!(result.command, "ping");
    assert!(matches!(result.value, RedisValue::String(value) if value == "PONG"));

    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");
}

#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn readonly_connection_rejects_write_commands() {
    let state = AppState::default();
    let opened = open_connection(&state, config(true))
        .await
        .expect("connection should open");
    let key = format!("trdm:readonly:{}", uuid::Uuid::new_v4());

    let err = match execute_cli(&state, &opened.connection_id, &format!("set {key} value")).await {
        Ok(_) => {
            close_connection(&state, &opened.connection_id)
                .await
                .expect("readonly connection should close before cleanup");
            let writable = open_connection(&state, config(false))
                .await
                .expect("writable connection should open for cleanup");
            execute_cli(&state, &writable.connection_id, &format!("del {key}"))
                .await
                .expect("cleanup should delete unexpected readonly write");
            close_connection(&state, &writable.connection_id)
                .await
                .expect("writable cleanup connection should close");
            panic!("readonly connection allowed SET command");
        }
        Err(err) => err,
    };

    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");

    assert!(matches!(err, AppError::ReadonlyWriteRejected(command) if command == "set"));
}

#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn closed_connection_returns_connection_not_found() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false))
        .await
        .expect("connection should open");

    close_connection(&state, &opened.connection_id)
        .await
        .expect("connection should close");

    let err = execute_cli(&state, &opened.connection_id, "ping")
        .await
        .expect_err("closed connection should not execute commands");

    assert!(matches!(err, AppError::ConnectionNotFound(id) if id == opened.connection_id));
}

/// 可写会话的 CLI 里敲 `SELECT 1`：必须被拒，而且之后功能路径的读写仍落在会话的 db。
///
/// 会话是 DB 级的，CLI 与功能路径共用同一个会话 executor —— 放行的话，侧栏还显示 db0，
/// 之后打开的 key、保存的值却都落在 db1。见 doc/backend/sessions.md「CLI 不能切库」。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn writable_cli_rejects_select_and_feature_path_stays_on_session_db() {
    use base64::Engine;
    let state = AppState::default();
    let mut session_config = config(false);
    session_config.db = Some(0);
    let session = open_connection(&state, session_config)
        .await
        .expect("writable connection should open");
    let mut db1_config = config(false);
    db1_config.db = Some(1);
    let db1 = open_connection(&state, db1_config)
        .await
        .expect("db1 probe connection should open");
    let key = format!("trdm:cli-select:{}", uuid::Uuid::new_v4());

    let result = async {
        // 大小写都拦；拒绝不能依赖会话只读。RESET 同理：它会把连接切回 db0
        for (line, expected) in [
            ("SELECT 1", "SELECT"),
            ("select 1", "SELECT"),
            ("Select 1", "SELECT"),
            ("reset", "RESET"),
        ] {
            match execute_cli(&state, &session.connection_id, line).await {
                Err(AppError::CliCommandRejected { command, .. }) if command == expected => {}
                Err(other) => {
                    return Err(format!("`{line}` rejected for the wrong reason: {other:?}"))
                }
                Ok(_) => return Err(format!("a writable session executed `{line}`")),
            }
        }

        // 功能路径的写与读都还在 db0
        let encoded = base64::engine::general_purpose::STANDARD.encode(b"stays");
        set_string_value(&state, &session.connection_id, &key, &encoded)
            .await
            .map_err(|err| format!("the feature-path write should succeed: {err:?}"))?;
        let stored = get_string_value(&state, &session.connection_id, &key)
            .await
            .map_err(|err| format!("the feature-path read should succeed: {err:?}"))?;
        if stored.text.as_deref() != Some("stays") {
            return Err(format!("the session read back {stored:?}"));
        }

        // 独立的 db1 连接看不到它：写入没有漂到别的库
        match execute_cli(&state, &db1.connection_id, &format!("exists {key}")).await {
            Ok(reply) if matches!(reply.value, RedisValue::Integer(0)) => {}
            Ok(reply) => return Err(format!("the key leaked into db1: {:?}", reply.value)),
            Err(err) => return Err(format!("probing db1 failed: {err:?}")),
        }
        Ok::<_, String>(())
    }
    .await;

    // 清理两个库：万一 SELECT 被放行，键会落在 db1
    let cleanup0 = delete_keys(&state, &session.connection_id, std::slice::from_ref(&key)).await;
    let cleanup1 = delete_keys(&state, &db1.connection_id, std::slice::from_ref(&key)).await;
    close_connection(&state, &db1.connection_id)
        .await
        .expect("db1 probe connection should close");
    close_connection(&state, &session.connection_id)
        .await
        .expect("writable connection should close");
    cleanup0.expect("db0 cleanup should succeed");
    cleanup1.expect("db1 cleanup should succeed");
    result.expect("the CLI must not switch the session's db");
}

/// 改连接状态的命令被拦下之后，同一会话上的功能路径照常工作。
///
/// 放行时的后果是实测出来的（见 `cli::SessionStateRule`）：MULTI 之后功能路径的写入报成功却只是
/// 排进了队列、订阅与 MONITOR 之后一律被服务端拒绝、CLIENT REPLY 之后一直超时、HELLO 3 之后
/// INFO 的读数变空、AUTH 之后身份换掉。所以每拒一条都要回头确认功能路径的读写与身份。
#[tokio::test]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn writable_cli_rejects_session_state_commands_and_feature_path_keeps_working() {
    use base64::Engine;
    let state = AppState::default();
    let session = open_connection(&state, config(false))
        .await
        .expect("writable connection should open");
    let key = format!("trdm:cli-state:{}", uuid::Uuid::new_v4());
    let user = format!("trdm-cli-state-{}", uuid::Uuid::new_v4().simple());

    let result = async {
        execute_cli(
            &state,
            &session.connection_id,
            &format!("ACL SETUSER {user} on >pw ~* +@all"),
        )
        .await
        .map_err(|err| format!("creating the probe user failed: {err:?}"))?;

        let rejected = [
            ("MULTI", "MULTI"),
            ("watch k", "WATCH"),
            ("SUBSCRIBE ch", "SUBSCRIBE"),
            ("psubscribe c*", "PSUBSCRIBE"),
            ("MONITOR", "MONITOR"),
            ("CLIENT REPLY OFF", "CLIENT REPLY OFF"),
            ("client reply skip", "CLIENT REPLY SKIP"),
            ("HELLO 3", "HELLO 3"),
            ("QUIT", "QUIT"),
            ("AUTH {user} pw", "AUTH"),
            ("HELLO 2 AUTH {user} pw", "HELLO … AUTH"),
        ];
        for (index, (line, expected)) in rejected.into_iter().enumerate() {
            let line = line.replace("{user}", &user);
            match execute_cli(&state, &session.connection_id, &line).await {
                Err(AppError::CliCommandRejected { command, .. }) if command == expected => {}
                Err(other) => {
                    return Err(format!("`{line}` rejected for the wrong reason: {other:?}"))
                }
                Ok(_) => return Err(format!("a writable session executed `{line}`")),
            }

            let value = format!("v{index}");
            let encoded = base64::engine::general_purpose::STANDARD.encode(value.as_bytes());
            set_string_value(&state, &session.connection_id, &key, &encoded)
                .await
                .map_err(|err| format!("after `{line}`: the feature-path write failed: {err:?}"))?;
            let stored = get_string_value(&state, &session.connection_id, &key)
                .await
                .map_err(|err| format!("after `{line}`: the feature-path read failed: {err:?}"))?;
            if stored.text.as_deref() != Some(value.as_str()) {
                return Err(format!("after `{line}`: the session read back {stored:?}"));
            }
            match execute_cli(&state, &session.connection_id, "ACL WHOAMI").await {
                Ok(reply) if matches!(&reply.value, RedisValue::String(name) if name == "default") => {}
                other => return Err(format!("after `{line}`: the session identity is {other:?}")),
            }
        }

        // 实测无害的照常放行
        for line in ["CLIENT SETNAME trdm-cli", "CLIENT NO-EVICT on", "HELLO 2", "CLIENT REPLY ON"] {
            execute_cli(&state, &session.connection_id, line)
                .await
                .map_err(|err| format!("`{line}` should run: {err:?}"))?;
        }
        get_string_value(&state, &session.connection_id, &key)
            .await
            .map_err(|err| format!("the session should still read after the allowed commands: {err:?}"))?;
        Ok::<_, String>(())
    }
    .await;

    let _ = execute_cli(
        &state,
        &session.connection_id,
        &format!("ACL DELUSER {user}"),
    )
    .await;
    let cleanup = delete_keys(&state, &session.connection_id, std::slice::from_ref(&key)).await;
    close_connection(&state, &session.connection_id)
        .await
        .expect("writable connection should close");
    cleanup.expect("cleanup should succeed");
    result.expect("CLI commands must not change the session's connection state");
}

/// 阻塞命令走一次性的专用连接：等待期间会话照常响应，等到的值照常回来。
///
/// 在共用连接上，`BLPOP q 0` 让客户端超时之后服务端那条连接仍然挂着，之后功能路径的每条命令
/// 都超时（实测），所以这里断言的是「等待期间功能路径不受影响」，而不只是「命令能执行」。
#[tokio::test(flavor = "multi_thread")]
#[serial]
#[ignore = "requires a local Redis instance"]
async fn blocking_cli_commands_wait_on_a_dedicated_connection() {
    use base64::Engine;
    use std::time::{Duration, Instant};
    let state = AppState::default();
    let session = open_connection(&state, config(false))
        .await
        .expect("writable connection should open");
    let token = uuid::Uuid::new_v4();
    let queue = format!("trdm:cli-block:{token}:q");
    let key = format!("trdm:cli-block:{token}:k");

    let result = async {
        // 无限等待与超过上限的拒绝；WAIT 只能在会话上短等
        for (line, expected) in [("BLPOP {q} 0", "BLPOP"), ("BLPOP {q} 301", "BLPOP"), ("WAIT 0 0", "WAIT")] {
            let line = line.replace("{q}", &queue);
            match execute_cli(&state, &session.connection_id, &line).await {
                Err(AppError::CliCommandRejected { command, .. }) if command == expected => {}
                other => return Err(format!("`{line}` should be rejected: {other:?}")),
            }
        }
        execute_cli(&state, &session.connection_id, "WAIT 0 100")
            .await
            .map_err(|err| format!("a short WAIT should run on the session: {err:?}"))?;

        // 等待超时：服务端先回 nil
        let started = Instant::now();
        let timed_out = execute_cli(&state, &session.connection_id, &format!("BLPOP {queue} 0.2"))
            .await
            .map_err(|err| format!("a bounded BLPOP should time out cleanly: {err:?}"))?;
        if !matches!(timed_out.value, RedisValue::Null) || started.elapsed() > Duration::from_secs(5) {
            return Err(format!("BLPOP 0.2 returned {:?} after {:?}", timed_out.value, started.elapsed()));
        }

        // 后台等，前台照常读写，然后喂一个元素让它返回
        let waiting = {
            let state = state.clone();
            let id = session.connection_id.clone();
            let line = format!("BLPOP {queue} 10");
            tokio::spawn(async move { execute_cli(&state, &id, &line).await })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        let started = Instant::now();
        let encoded = base64::engine::general_purpose::STANDARD.encode(b"meanwhile");
        set_string_value(&state, &session.connection_id, &key, &encoded)
            .await
            .map_err(|err| format!("the feature path should write while BLPOP waits: {err:?}"))?;
        get_string_value(&state, &session.connection_id, &key)
            .await
            .map_err(|err| format!("the feature path should read while BLPOP waits: {err:?}"))?;
        if started.elapsed() > Duration::from_secs(2) {
            return Err(format!("the feature path waited {:?} behind BLPOP", started.elapsed()));
        }
        execute_cli(&state, &session.connection_id, &format!("RPUSH {queue} payload"))
            .await
            .map_err(|err| format!("RPUSH failed: {err:?}"))?;
        let popped = tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .map_err(|_| "BLPOP never returned".to_string())?
            .map_err(|err| format!("the BLPOP task panicked: {err}"))?
            .map_err(|err| format!("BLPOP failed: {err:?}"))?;
        match popped.value {
            RedisValue::Array(items)
                if matches!(items.as_slice(), [RedisValue::String(k), RedisValue::String(v)] if *k == queue && v == "payload") => {}
            other => return Err(format!("BLPOP returned {other:?}")),
        }
        Ok::<_, String>(())
    }
    .await;

    let cleanup = delete_keys(
        &state,
        &session.connection_id,
        &[queue.clone(), key.clone()],
    )
    .await;
    close_connection(&state, &session.connection_id)
        .await
        .expect("writable connection should close");
    cleanup.expect("cleanup should succeed");
    result.expect("blocking CLI commands must not hold the session");
}

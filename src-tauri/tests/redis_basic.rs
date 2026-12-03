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
                Err(AppError::CliDbSwitchRejected(command)) if command == expected => {}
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

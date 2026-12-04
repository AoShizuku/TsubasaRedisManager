//! 位图模式的端到端测试：窗口读取、`SETBIT`、分块 `BITPOS` / `BITCOUNT`。
//! 默认忽略，由 scripts/dev/e2e.ps1 运行。
//!
//! 单元测试只看得到发出去的范围；位序（字节内 offset 0 是最高位）、`BITPOS` 找 0 时
//! 显式 `end` 的返回值、越界 `SETBIT` 的补零扩展、集群落点，只能对着真实服务端验证。
//! 见 doc/backend/ipc-contract.md「位图」与 doc/backend/tasks.md「位图计数：块是单位」。
//!
//! 单机：`TEST_REDIS_HOST` / `TEST_REDIS_PORT`；集群：`PHASE2_HOST` / `PHASE2_CLUSTER_PORT`。

use std::sync::{atomic::AtomicBool, Arc};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serial_test::serial;
use tsubasa_redis_manager_lib::error::AppError;
use tsubasa_redis_manager_lib::models::{ConnectionConfig, RedisValue};
use tsubasa_redis_manager_lib::services::connection::{
    close_connection, execute_cli, open_connection,
};
use tsubasa_redis_manager_lib::services::task::{count_bits_in_chunks, BitCountEnd};
use tsubasa_redis_manager_lib::services::values::{
    bitcount, bitpos, get_string_range, set_bit, set_string_value, BITPOS_SCAN_LIMIT,
};
use tsubasa_redis_manager_lib::state::AppState;

const MIB: u64 = 1024 * 1024;

fn required_env(key: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| panic!("{key} is required (run scripts/dev/e2e.ps1)"))
}

fn config(readonly: bool) -> ConnectionConfig {
    ConnectionConfig {
        host: required_env("TEST_REDIS_HOST"),
        port: required_env("TEST_REDIS_PORT").parse().unwrap(),
        auth: None,
        username: None,
        db: Some(0),
        name: Some("bitmap e2e".into()),
        separator: Some(":".into()),
        connection_read_only: Some(readonly),
        cluster: Some(false),
        ssl_options: None,
        ssh_options: None,
        sentinel_options: None,
    }
}

fn cluster_config() -> ConnectionConfig {
    ConnectionConfig {
        host: required_env("PHASE2_HOST"),
        port: required_env("PHASE2_CLUSTER_PORT").parse().unwrap(),
        auth: None,
        username: None,
        db: None,
        name: Some("bitmap cluster e2e".into()),
        separator: Some(":".into()),
        connection_read_only: Some(false),
        cluster: Some(true),
        ssl_options: None,
        ssh_options: None,
        sentinel_options: None,
    }
}

async fn cli(state: &AppState, id: &str, line: &str) -> RedisValue {
    execute_cli(state, id, line)
        .await
        .unwrap_or_else(|err| panic!("{line} failed: {err:?}"))
        .value
}

async fn int(state: &AppState, id: &str, line: &str) -> i64 {
    match cli(state, id, line).await {
        RedisValue::Integer(value) => value,
        other => panic!("{line} returned {other:?}"),
    }
}

fn bytes_of(range: &tsubasa_redis_manager_lib::models::RedisText) -> Vec<u8> {
    match (&range.text, &range.base64) {
        (Some(text), _) => text.as_bytes().to_vec(),
        (None, Some(base64)) => STANDARD.decode(base64).unwrap(),
        _ => Vec::new(),
    }
}

fn not_cancelled() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn key(name: &str) -> String {
    format!("bitmap:e2e:{}:{name}", uuid::Uuid::new_v4())
}

/// 整个功能的核心：`SETBIT k 0 1` 之后第一个字节是 `0x80` 而不是 `0x01`。
/// 顺带看 `SETBIT` 返回原值、写后 TTL 不动。
#[tokio::test]
#[serial]
#[ignore = "requires a writable Redis"]
async fn setbit_zero_is_the_most_significant_bit_and_keeps_the_ttl() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false)).await.unwrap();
    let id = opened.connection_id.as_str();
    let k = key("order");

    let result = async {
        assert_eq!(set_bit(&state, id, &k, 0, 1).await.unwrap(), 0);
        cli(&state, id, &format!("EXPIRE {k} 600")).await;
        assert_eq!(
            set_bit(&state, id, &k, 0, 1).await.unwrap(),
            1,
            "SETBIT returns the old bit"
        );
        assert_eq!(set_bit(&state, id, &k, 9, 1).await.unwrap(), 0);

        let range = get_string_range(&state, id, &k, 0, 4096).await.unwrap();
        assert_eq!(range.strlen, 2);
        assert_eq!(range.data.total_bytes, None, "a window is not a truncation");
        assert_eq!(bytes_of(&range.data), vec![0x80, 0x40]);

        let ttl = int(&state, id, &format!("TTL {k}")).await;
        assert!(
            (1..=600).contains(&ttl),
            "SETBIT must not touch the TTL, got {ttl}"
        );
    }
    .await;

    cli(&state, id, &format!("DEL {k}")).await;
    close_connection(&state, id).await.unwrap();
    result
}

/// 窗口从任意字节起，末尾是闭区间；越过值末尾的窗口只回真实存在的字节。
#[tokio::test]
#[serial]
#[ignore = "requires a writable Redis"]
async fn a_window_starts_anywhere_and_stops_at_the_end_of_the_value() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false)).await.unwrap();
    let id = opened.connection_id.as_str();
    let k = key("window");
    let value: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();

    let result = async {
        set_string_value(&state, id, &k, &STANDARD.encode(&value))
            .await
            .unwrap();

        let middle = get_string_range(&state, id, &k, 4096, 4096).await.unwrap();
        assert_eq!(middle.strlen, 10_000);
        assert_eq!(bytes_of(&middle.data), value[4096..8192].to_vec());

        let tail = get_string_range(&state, id, &k, 8192, 4096).await.unwrap();
        assert_eq!(bytes_of(&tail.data), value[8192..].to_vec());

        let past = get_string_range(&state, id, &k, 20_000, 4096)
            .await
            .unwrap();
        assert!(bytes_of(&past.data).is_empty());

        let missing = get_string_range(&state, id, &key("missing"), 0, 4096)
            .await
            .unwrap();
        assert_eq!(missing.strlen, 0);
        assert!(bytes_of(&missing.data).is_empty());

        assert!(matches!(
            get_string_range(&state, id, &k, 0, 64 * 1024 + 1).await,
            Err(AppError::InvalidCommand(_))
        ));

        // 类型被换掉：如实报 WRONGTYPE，不吞成空值
        cli(&state, id, &format!("DEL {k}")).await;
        cli(&state, id, &format!("RPUSH {k} a")).await;
        let wrong = get_string_range(&state, id, &k, 0, 4096).await;
        assert!(wrong.is_err(), "WRONGTYPE must surface, got {wrong:?}");
    }
    .await;

    cli(&state, id, &format!("DEL {k}")).await;
    close_connection(&state, id).await.unwrap();
    result
}

/// 越界 `SETBIT` 把值补零扩展到 `offset / 8 + 1`；超过 2³² − 1 在发命令之前就被拒。
#[tokio::test]
#[serial]
#[ignore = "requires a writable Redis"]
async fn setbit_past_the_end_extends_the_value_with_zero_bytes() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false)).await.unwrap();
    let id = opened.connection_id.as_str();
    let k = key("extend");

    let result = async {
        set_bit(&state, id, &k, 3, 1).await.unwrap();
        assert_eq!(int(&state, id, &format!("STRLEN {k}")).await, 1);
        set_bit(&state, id, &k, 119, 1).await.unwrap();
        assert_eq!(int(&state, id, &format!("STRLEN {k}")).await, 119 / 8 + 1);

        let range = get_string_range(&state, id, &k, 0, 4096).await.unwrap();
        let bytes = bytes_of(&range.data);
        assert_eq!(bytes[0], 0x10);
        assert!(bytes[1..14].iter().all(|byte| *byte == 0));
        assert_eq!(bytes[14], 0x01);

        assert!(matches!(
            set_bit(&state, id, &k, 4_294_967_296, 1).await,
            Err(AppError::InvalidCommand(_))
        ));
        assert!(matches!(
            set_bit(&state, id, &k, 0, 2).await,
            Err(AppError::InvalidCommand(_))
        ));
    }
    .await;

    cli(&state, id, &format!("DEL {k}")).await;
    close_connection(&state, id).await.unwrap();
    result
}

/// 全 1 的值找 0：每块显式给 `end`，所以回的是「没有」而不是末尾之后的越界位置。
/// 命中落在第二个 1 MiB 块里时，位置照样是全值的 bit offset。
#[tokio::test]
#[serial]
#[ignore = "requires a writable Redis"]
async fn bitpos_finds_zeros_across_chunk_boundaries_and_never_runs_past_the_end() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false)).await.unwrap();
    let id = opened.connection_id.as_str();
    let k = key("bitpos");
    let len = (MIB + 10) as usize;

    let result = async {
        set_string_value(&state, id, &k, &STANDARD.encode(vec![0xffu8; len]))
            .await
            .unwrap();

        let none = bitpos(&state, id, &k, 0, 0).await.unwrap();
        assert_eq!(none.position, None, "an all-ones value has no zero");
        assert_eq!(none.scanned_to_byte, len as u64);
        assert_eq!(none.strlen, len as u64);

        let target = (MIB + 3) * 8 + 5;
        set_bit(&state, id, &k, target, 0).await.unwrap();
        let hit = bitpos(&state, id, &k, 0, 0).await.unwrap();
        assert_eq!(hit.position, Some(target));
        // 从命中字节之后找：没有了
        let after = bitpos(&state, id, &k, 0, MIB + 4).await.unwrap();
        assert_eq!(after.position, None);
        // 起点已在末尾之后：一条都不发
        let past = bitpos(&state, id, &k, 1, len as u64 + 5).await.unwrap();
        assert_eq!(past.position, None);
        assert_eq!(past.scanned_to_byte, len as u64);
    }
    .await;

    cli(&state, id, &format!("DEL {k}")).await;
    close_connection(&state, id).await.unwrap();
    result
}

/// 一次调用最多扫 16 MiB，没找到就报断点，从断点接着找能走到末尾。
#[tokio::test]
#[serial]
#[ignore = "requires a writable Redis"]
async fn bitpos_stops_at_the_scan_limit_and_resumes_from_the_break() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false)).await.unwrap();
    let id = opened.connection_id.as_str();
    let k = key("limit");
    let len = 20 * MIB;

    let result = async {
        // 补零扩展出一个 20 MiB 的全 0 值，最后一位置 1
        set_bit(&state, id, &k, len * 8 - 1, 1).await.unwrap();

        let first = bitpos(&state, id, &k, 1, 0).await.unwrap();
        assert_eq!(first.position, None);
        assert_eq!(first.scanned_to_byte, BITPOS_SCAN_LIMIT);

        let second = bitpos(&state, id, &k, 1, first.scanned_to_byte)
            .await
            .unwrap();
        assert_eq!(second.position, Some(len * 8 - 1));
    }
    .await;

    cli(&state, id, &format!("DEL {k}")).await;
    close_connection(&state, id).await.unwrap();
    result
}

/// 分块计数之和等于整值 `BITCOUNT`，1 的位置特意压在块边界两侧。
/// `redis_bitcount` 只收不超过 1 MiB 的值。
#[tokio::test]
#[serial]
#[ignore = "requires a writable Redis"]
async fn chunked_bitcount_adds_up_to_the_whole_value() {
    let state = AppState::default();
    let opened = open_connection(&state, config(false)).await.unwrap();
    let id = opened.connection_id.as_str();
    let k = key("count");
    let small = key("count-small");

    let result = async {
        let len = 2 * MIB + MIB / 2;
        let offsets = [
            0,
            7,
            MIB * 8 - 1,
            MIB * 8,
            MIB * 8 + 1,
            2 * MIB * 8 - 1,
            2 * MIB * 8,
            len * 8 - 1,
        ];
        for offset in offsets {
            set_bit(&state, id, &k, offset, 1).await.unwrap();
        }
        let whole = int(&state, id, &format!("BITCOUNT {k}")).await as u64;
        assert_eq!(whole, offsets.len() as u64);

        match count_bits_in_chunks(&state, id, &k, len, &not_cancelled(), &mut ()).await {
            BitCountEnd::Completed {
                ones,
                bytes,
                counts,
                first_failure,
            } => {
                assert_eq!(ones, whole);
                assert_eq!(bytes, len);
                assert_eq!(counts.processed, 3, "2.5 MiB is three 1 MiB chunks");
                assert_eq!(counts.succeeded, 3);
                assert_eq!(counts.failed, 0);
                assert_eq!(first_failure, None);
            }
            other => panic!("the count should complete, got {other:?}"),
        }

        let cancelled = Arc::new(AtomicBool::new(true));
        assert!(matches!(
            count_bits_in_chunks(&state, id, &k, len, &cancelled, &mut ()).await,
            BitCountEnd::Cancelled(_)
        ));

        // 一条命令的计数只收小值
        assert!(matches!(
            bitcount(&state, id, &k).await,
            Err(AppError::InvalidCommand(_))
        ));
        set_bit(&state, id, &small, 100, 1).await.unwrap();
        set_bit(&state, id, &small, 4000 * 8, 1).await.unwrap();
        assert_eq!(bitcount(&state, id, &small).await.unwrap(), 2);
    }
    .await;

    cli(&state, id, &format!("DEL {k} {small}")).await;
    close_connection(&state, id).await.unwrap();
    result
}

/// 只读会话：`SETBIT` 被拒，读窗口、查找、计数照常。
#[tokio::test]
#[serial]
#[ignore = "requires a writable Redis"]
async fn a_readonly_session_reads_and_finds_but_cannot_set_bits() {
    let state = AppState::default();
    let writer = open_connection(&state, config(false)).await.unwrap();
    let reader = open_connection(&state, config(true)).await.unwrap();
    assert!(reader.readonly);
    let k = key("readonly");

    let result = async {
        set_bit(&state, &writer.connection_id, &k, 12, 1)
            .await
            .unwrap();
        let id = reader.connection_id.as_str();

        assert!(matches!(
            set_bit(&state, id, &k, 0, 1).await,
            Err(AppError::ReadonlyWriteRejected(_))
        ));
        let range = get_string_range(&state, id, &k, 0, 4096).await.unwrap();
        assert_eq!(bytes_of(&range.data), vec![0x00, 0x08]);
        assert_eq!(
            bitpos(&state, id, &k, 1, 0).await.unwrap().position,
            Some(12)
        );
        assert_eq!(bitcount(&state, id, &k).await.unwrap(), 1);
    }
    .await;

    cli(&state, &writer.connection_id, &format!("DEL {k}")).await;
    close_connection(&state, &reader.connection_id)
        .await
        .unwrap();
    close_connection(&state, &writer.connection_id)
        .await
        .unwrap();
    result
}

/// 集群下每条命令都落在 key 所在的节点。「结果对」证明不了路由对——打错节点 redis-rs
/// 会跟着 MOVED 转发——所以断言各主节点的 `rejected_calls` 不变（Redis 7.0+）。
#[tokio::test]
#[serial]
#[ignore = "requires a Redis cluster"]
async fn cluster_bitmap_commands_land_on_the_node_that_owns_the_key() {
    let state = AppState::default();
    let opened = open_connection(&state, cluster_config()).await.unwrap();
    let id = opened.connection_id.as_str();
    // 多个 key 散到不同槽位，任一条被打错节点都会留下 rejected_calls
    let keys: Vec<String> = (0..12)
        .map(|index| key(&format!("cluster:{index}")))
        .collect();

    let result = async {
        let before = rejected_bitmap_calls(&state, id).await?;
        for k in &keys {
            assert_eq!(set_bit(&state, id, k, 10, 1).await.unwrap(), 0);
            let range = get_string_range(&state, id, k, 0, 4096).await.unwrap();
            assert_eq!(bytes_of(&range.data), vec![0x00, 0x20]);
            assert_eq!(
                bitpos(&state, id, k, 1, 0).await.unwrap().position,
                Some(10)
            );
            assert_eq!(bitcount(&state, id, k).await.unwrap(), 1);
            match count_bits_in_chunks(&state, id, k, 2, &not_cancelled(), &mut ()).await {
                BitCountEnd::Completed { ones, .. } => assert_eq!(ones, 1),
                other => panic!("the count should complete, got {other:?}"),
            }
        }
        let rejected = rejected_bitmap_calls(&state, id).await? - before;
        Ok::<_, String>(rejected)
    }
    .await;

    for k in &keys {
        let _ = execute_cli(&state, id, &format!("DEL {k}")).await;
    }
    close_connection(&state, id).await.unwrap();

    let rejected = result.expect("the cluster bitmap commands should run");
    assert_eq!(
        rejected, 0,
        "{rejected} bitmap call(s) were sent to a node that does not own the slot and got MOVED"
    );
}

/// 各主节点上位图命令被 MOVED 拒掉的累计次数，同 `redis_import_export.rs` 的 `rejected_transfer_calls`。
async fn rejected_bitmap_calls(state: &AppState, connection_id: &str) -> Result<u64, String> {
    let result = execute_cli(state, connection_id, "CLUSTER NODES")
        .await
        .map_err(|err| format!("CLUSTER NODES failed: {err}"))?;
    let RedisValue::String(nodes) = result.value else {
        return Err(format!("CLUSTER NODES returned {:?}", result.value));
    };
    let mut total = 0;
    for line in nodes.lines() {
        let mut fields = line.split_whitespace();
        let (Some(_), Some(address), Some(flags)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if !flags.split(',').any(|flag| flag == "master") {
            continue;
        }
        let address = address.split('@').next().unwrap_or(address);
        let client = redis::Client::open(format!("redis://{address}/"))
            .map_err(|err| format!("bad node address {address}: {err}"))?;
        let mut connection = client
            .get_multiplexed_async_connection()
            .await
            .map_err(|err| format!("connect to {address} failed: {err}"))?;
        let info: String = redis::cmd("INFO")
            .arg("commandstats")
            .query_async(&mut connection)
            .await
            .map_err(|err| format!("INFO commandstats on {address} failed: {err}"))?;
        for stat in [
            "cmdstat_strlen",
            "cmdstat_getrange",
            "cmdstat_setbit",
            "cmdstat_bitpos",
            "cmdstat_bitcount",
        ] {
            total += rejected_calls(&info, stat).map_err(|err| format!("{address}: {err}"))?;
        }
    }
    Ok(total)
}

/// 没执行过这条命令时没有那一行，计 0；有那一行却没有 `rejected_calls` 说明早于 Redis 7.0，报错。
fn rejected_calls(info: &str, stat: &str) -> Result<u64, String> {
    let Some(fields) = info
        .lines()
        .find_map(|line| line.trim().strip_prefix(stat)?.strip_prefix(':'))
    else {
        return Ok(0);
    };
    fields
        .split(',')
        .find_map(|field| field.strip_prefix("rejected_calls="))
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| "commandstats has no rejected_calls (needs Redis 7.0+)".to_string())
}

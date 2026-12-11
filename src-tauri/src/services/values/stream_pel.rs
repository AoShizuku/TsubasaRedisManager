use super::decode_arg;
use super::stream_groups::translate_group_error;
use super::stream_write::{
    add_count, invalid_stream_id, parse_stream_id, partial_stream_fault, send_stream_chunks,
    stream_fault, stream_id_chunks, unique_ids, MAX_STREAM_BATCH_IDS,
};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::services::capabilities::{self, CapabilityId};
use crate::services::connection::writable_runtime;
use crate::services::redis_values::optional_bytes;
use crate::state::AppState;
use serde::{Deserialize, Serialize};

/* ── STREAM 消费组：确认与认领 ────────────────────────── */

/// 校验并分块拼 `XACK key group id…`。
fn build_xack_chunks(key: &[u8], group: &[u8], ids: &[String]) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "ack")?
        .map(|chunk| {
            let mut command = redis::cmd("XACK");
            command.arg(key).arg(group).arg(chunk);
            command
        })
        .collect())
}

/// 校验并分块拼 `XCLAIM key group consumer min-idle id… JUSTID`。
///
/// 只带 `JUSTID`：从界面上把消息转给另一个消费者是管理动作，不是一次投递，不该递增投递次数——
/// 投递次数是死信判断的依据，管理员挪一次就加一，会让消息更早进死信。
/// `IDLE` / `TIME` / `RETRYCOUNT` / `FORCE` / `LASTID` 是文档标明的内部参数，不发。
fn build_xclaim_chunks(
    key: &[u8],
    group: &[u8],
    consumer: &[u8],
    min_idle_ms: u64,
    ids: &[String],
) -> AppResult<Vec<redis::Cmd>> {
    // 服务端收空名字并真的建出一个叫 "" 的消费者，界面上它没法被认出来
    if consumer.is_empty() {
        return Err(stream_fault(ErrorCode::StreamInvalidConsumer));
    }
    Ok(stream_id_chunks(ids, "claim")?
        .map(|chunk| {
            let mut command = redis::cmd("XCLAIM");
            command
                .arg(key)
                .arg(group)
                .arg(consumer)
                .arg(min_idle_ms)
                .arg(chunk)
                .arg("JUSTID");
            command
        })
        .collect())
}

/// 一串 ID（`JUSTID` 的回复形状）。nil 当成空：老服务端对空结果有时回 nil。
/// 某一格不是字符串就整次报错 —— 悄悄跳过会让调用方少算一条已经发生的认领。
fn id_array(value: redis::Value, command: &str) -> AppResult<Vec<String>> {
    let items = match value {
        redis::Value::Array(items) => items,
        redis::Value::Nil => Vec::new(),
        _ => {
            return Err(AppError::RedisCommandFailed(format!(
                "{command} reply is malformed: not an array"
            )))
        }
    };
    items
        .iter()
        .map(|item| {
            optional_bytes(Some(item))
                .map(|id| String::from_utf8_lossy(&id).into_owned())
                .ok_or_else(|| {
                    AppError::RedisCommandFailed(format!(
                        "{command} reply is malformed: an ID is not a string"
                    ))
                })
        })
        .collect()
}

/// `XCLAIM … JUSTID` 的回复：认领到的 ID。不在 PEL 的、闲置不足 `min-idle` 的、
/// （7.0 起）条目已被删除的都不在里面。
fn absorb_claimed(claimed: &mut Vec<String>, value: redis::Value) -> AppResult<()> {
    claimed.extend(id_array(value, "XCLAIM")?);
    Ok(())
}

/// XACK 重复执行无害：已经确认过的不在 PEL 里，不计数也不报错。
fn partial_ack_fault(acked: u64, error: AppError) -> AppError {
    partial_stream_fault(ErrorCode::StreamAckPartial, &[("acked", acked)], error)
}

/// 已认领的那些闲置时间已经清零，按原来的最小闲置时间重试不会再认领它们一次。
fn partial_claim_fault(claimed: usize, error: AppError) -> AppError {
    partial_stream_fault(
        ErrorCode::StreamClaimPartial,
        &[("claimed", claimed as u64)],
        error,
    )
}

/// XACK，返回实际确认数：不在 PEL 里的（已被确认过、从未投递过）不计。
///
/// 组或 key 不存在时服务端回 0 而不报错（`XCLAIM` 则报 `NOGROUP`）；前端成功后会重读组表，
/// 组不在了在那一步认出来。
pub async fn stream_ack(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    ids: &[String],
) -> AppResult<u64> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let commands = build_xack_chunks(key, &group, &unique_ids(ids))?;
    if commands.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "XACK").await?;
    let mut executor = runtime.executor.lock().await;
    send_stream_chunks(
        &mut executor,
        commands,
        0,
        add_count,
        translate_group_error,
        std::convert::identity,
        |acked, error| partial_ack_fault(*acked, error),
    )
    .await
}

/// XCLAIM … JUSTID，返回认领到的 ID（按块的顺序拼接，块内是服务端的顺序）。
///
/// `min_idle_ms` 是乐观并发检查：闲置只会增长，除非这期间消息被重新投递或被别人认领，
/// 所以按读取时看到的闲置时间认领，等于「只认领我看到之后没人动过的」。
/// 目标消费者不存在时会被建出来；建出的时机随版本不同，见 doc/backend/ipc-contract.md「Stream 确认与认领」。
pub async fn stream_claim(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    consumer_base64: &str,
    min_idle_ms: u64,
    ids: &[String],
) -> AppResult<Vec<String>> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let consumer = decode_arg(consumer_base64)?;
    let commands = build_xclaim_chunks(key, &group, &consumer, min_idle_ms, &unique_ids(ids))?;
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let runtime = writable_runtime(state, connection_id, "XCLAIM").await?;
    let mut executor = runtime.executor.lock().await;
    send_stream_chunks(
        &mut executor,
        commands,
        Vec::new(),
        absorb_claimed,
        translate_group_error,
        std::convert::identity,
        |claimed, error| partial_claim_fault(claimed.len(), error),
    )
    .await
}

/* ── STREAM 消费组：恢复与清理 ────────────────────────── */

/// `XAUTOCLAIM` 每一轮的 `COUNT`。服务端每轮至多扫 `COUNT × 10` 条 PEL，
/// 所以它同时是单条命令阻塞时间的上界。
const AUTOCLAIM_BATCH: usize = 100;
/// 一次 `redis_stream_autoclaim` 最多认领的条数。认领到的 ID 整串带回界面，与带 ID 清单的写命令同一个量级。
const MAX_AUTOCLAIM_LIMIT: usize = MAX_STREAM_BATCH_IDS;
/// 一次调用最多发几轮。满足闲置条件的消息稀疏时，一轮可能扫了 1000 条只认领到几条；
/// 设上限是为了一次点击的耗时有界（同 `BITPOS_SCAN_LIMIT`），没扫完就由前端从 `next` 接着做。
const MAX_AUTOCLAIM_ROUNDS: usize = 100;
/// `XAUTOCLAIM` 的游标回到它表示 PEL 已经扫完。
const AUTOCLAIM_DONE: &str = "0-0";

/// `redis_stream_autoclaim` 的结果。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamAutoclaimResult {
    /// 认领到的 ID，按轮的顺序拼接。
    pub claimed: Vec<String>,
    /// 条目已不存在、被服务端顺手从 PEL 清掉的 ID（7.0 起；6.2 恒空，那里它们照常被认领）。
    pub deleted: Vec<String>,
    /// 下一次从哪里接着扫；`0-0` 表示扫完了。
    pub next: String,
}

/// 一轮 `XAUTOCLAIM … JUSTID` 的回复。
#[derive(Debug, PartialEq, Eq)]
struct AutoclaimRound {
    next: String,
    claimed: Vec<String>,
    deleted: Vec<String>,
}

fn malformed_xautoclaim(what: &str) -> AppError {
    AppError::RedisCommandFailed(format!("XAUTOCLAIM reply is malformed: {what}"))
}

/// `[next, claimed, deleted]`（7.0+）或 `[next, claimed]`（6.2）。`JUSTID` 下第二格是一串 ID（e2e 实测）。
fn parse_xautoclaim(value: redis::Value) -> AppResult<AutoclaimRound> {
    let redis::Value::Array(parts) = value else {
        return Err(malformed_xautoclaim("not an array"));
    };
    if !(2..=3).contains(&parts.len()) {
        return Err(malformed_xautoclaim("does not have two or three parts"));
    }
    let mut parts = parts.into_iter();
    let next = parts
        .next()
        .and_then(|cursor| optional_bytes(Some(&cursor)))
        .map(|cursor| String::from_utf8_lossy(&cursor).into_owned())
        .ok_or_else(|| malformed_xautoclaim("the cursor is not a string"))?;
    let claimed = id_array(parts.next().unwrap_or(redis::Value::Nil), "XAUTOCLAIM")?;
    let deleted = match parts.next() {
        Some(deleted) => id_array(deleted, "XAUTOCLAIM")?,
        None => Vec::new(),
    };
    Ok(AutoclaimRound {
        next,
        claimed,
        deleted,
    })
}

/// 拼命令之前就能拒绝的：空消费者名（服务端会真的建出一个叫空串的消费者，同 `build_xclaim_chunks`）、
/// 不完整的起点、越界的上限。
fn check_autoclaim(consumer: &[u8], start: &str, limit: usize) -> AppResult<()> {
    if consumer.is_empty() {
        return Err(stream_fault(ErrorCode::StreamInvalidConsumer));
    }
    if parse_stream_id(start).is_none() {
        return Err(invalid_stream_id("autoclaimStart", start));
    }
    if limit == 0 || limit > MAX_AUTOCLAIM_LIMIT {
        return Err(AppError::coded(ErrorCode::StreamInvalidCount)
            .arg("what", "autoclaim")
            .arg("max", MAX_AUTOCLAIM_LIMIT)
            .arg("count", limit)
            .into());
    }
    Ok(())
}

/// 拼一轮 `XAUTOCLAIM key group consumer min-idle start COUNT n JUSTID`。
///
/// 只带 `JUSTID`，理由同 `build_xclaim_chunks`：管理员挪消息不是一次投递，不该递增投递次数。
fn build_xautoclaim(
    key: &[u8],
    group: &[u8],
    consumer: &[u8],
    min_idle_ms: u64,
    start: &str,
    count: usize,
) -> redis::Cmd {
    let mut command = redis::cmd("XAUTOCLAIM");
    command
        .arg(key)
        .arg(group)
        .arg(consumer)
        .arg(min_idle_ms)
        .arg(start)
        .arg("COUNT")
        .arg(count)
        .arg("JUSTID");
    command
}

/// 已经认领了一些之后的失败。已认领的闲置时间已经清零，`JUSTID` 也不加投递次数，所以重做是安全的。
fn partial_autoclaim_fault(done: &StreamAutoclaimResult, error: AppError) -> AppError {
    partial_stream_fault(
        ErrorCode::StreamAutoclaimPartial,
        &[
            ("claimed", done.claimed.len() as u64),
            ("cleaned", done.deleted.len() as u64),
        ],
        error,
    )
}

/// XAUTOCLAIM … JUSTID：从 `start` 起扫这个组的 PEL，把闲置至少 `min_idle_ms` 的认领给 `consumer`。
///
/// 循环发，直到游标回到 `0-0`、认领数到 `limit`（最后一轮的 `COUNT` 取剩余量），或轮数到
/// `MAX_AUTOCLAIM_ROUNDS`；返回 `next` 让前端接着做。每轮单独借一次连接，轮与轮之间交互命令可以插队。
///
/// 第一轮就失败原样返回（经 `translate_group_error`）；之后失败报 `redis.stream_autoclaim_partial`，
/// 只说已认领的部分 —— 前几轮已经生效，不能当没发生。回复形状不对同样按中途失败报。
/// 目标消费者不存在时会被建出来。
#[allow(clippy::too_many_arguments)]
pub async fn stream_autoclaim(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    consumer_base64: &str,
    min_idle_ms: u64,
    start: &str,
    limit: usize,
) -> AppResult<StreamAutoclaimResult> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let consumer = decode_arg(consumer_base64)?;
    check_autoclaim(&consumer, start, limit)?;
    let runtime = writable_runtime(state, connection_id, "XAUTOCLAIM").await?;
    capabilities::require(&runtime, CapabilityId::Xautoclaim)?;

    let mut done = StreamAutoclaimResult {
        next: start.to_string(),
        ..Default::default()
    };
    // 游标只往前走，同一条按说不会被报两次；万一服务端重复报，悬空引用的计数也不能翻倍
    let mut seen_deleted = std::collections::HashSet::new();
    for round in 0..MAX_AUTOCLAIM_ROUNDS {
        // 认领数到 limit 时循环已经停了；万一服务端回得比 COUNT 多，这里也不下溢、不发 COUNT 0
        // （已认领的照实带回，不截断 —— 那些消息确实已经转给了 consumer）
        let remaining = limit.saturating_sub(done.claimed.len());
        if remaining == 0 {
            break;
        }
        let count = AUTOCLAIM_BATCH.min(remaining);
        let command = build_xautoclaim(key, &group, &consumer, min_idle_ms, &done.next, count);
        let reply = {
            let mut executor = runtime.executor.lock().await;
            executor.query_raw(command).await
        };
        let reply = capabilities::guard(
            state,
            connection_id,
            &runtime,
            CapabilityId::Xautoclaim,
            reply,
        );
        let parsed = match reply {
            Ok(value) => parse_xautoclaim(value),
            Err(error) if round == 0 => return Err(translate_group_error(error)),
            Err(error) => Err(translate_group_error(error)),
        };
        let parsed = parsed.map_err(|error| partial_autoclaim_fault(&done, error))?;
        done.claimed.extend(parsed.claimed);
        for id in parsed.deleted {
            if seen_deleted.insert(id.clone()) {
                done.deleted.push(id);
            }
        }
        done.next = parsed.next;
        if done.next == AUTOCLAIM_DONE || done.claimed.len() >= limit {
            break;
        }
    }
    Ok(done)
}

/// XNACK 的三种模式，只差在投递次数：`silent` 减一（撤销这次投递），`fail` 不变，
/// `fatal` 置为 `LLONG_MAX`（永久失败的标记）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamNackMode {
    Silent,
    Fail,
    Fatal,
}

impl StreamNackMode {
    fn token(self) -> &'static str {
        match self {
            StreamNackMode::Silent => "SILENT",
            StreamNackMode::Fail => "FAIL",
            StreamNackMode::Fatal => "FATAL",
        }
    }
}

/// 校验并分块拼 `XNACK key group MODE IDS n id…`。
///
/// 不发 `RETRYCOUNT` / `FORCE`：文档标明是内部参数。
fn build_xnack_chunks(
    key: &[u8],
    group: &[u8],
    mode: StreamNackMode,
    ids: &[String],
) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "nack")?
        .map(|chunk| {
            let mut command = redis::cmd("XNACK");
            command
                .arg(key)
                .arg(group)
                .arg(mode.token())
                .arg("IDS")
                .arg(chunk.len())
                .arg(chunk);
            command
        })
        .collect())
}

/// 重复释放不是无害的：`silent` 每次都把投递次数再减一。已释放的持有者为空，重新加载后看得出来。
fn partial_nack_fault(released: u64, error: AppError) -> AppError {
    partial_stream_fault(
        ErrorCode::StreamNackPartial,
        &[("released", released)],
        error,
    )
}

/// 第一块（或唯一一块）超时、断线：这一块可能已经释放了，和中途失败同一个风险，但一条都确认不了。
/// 不算中途失败（不是 `_partial`）：一条都没确认。原错误进 `cause`；前端对它和对原错误
/// （超时、断线都是 `redis.command_failed`）一样处理 —— 不在「写之前就被拒」的名单里，整体重读。
fn unknown_nack_fault(error: AppError) -> AppError {
    AppError::coded(ErrorCode::StreamNackOutcomeUnknown)
        .cause(&error)
        .into()
}

/// XNACK，返回放回 PEL 的条数：不在 PEL 里的不计。已经没有持有者的照样计（再释放一次）。
///
/// 成功后这些消息没有持有者、最后投递时间置 0（之后任何认领都能立刻拿到），排到 PEL 头部优先再投递；
/// 不从 PEL 移除。组或 key 不存在报 `NOGROUP`（`translate_group_error`）。
pub async fn stream_nack(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    ids: &[String],
    mode: StreamNackMode,
) -> AppResult<u64> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let commands = build_xnack_chunks(key, &group, mode, &unique_ids(ids))?;
    if commands.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "XNACK").await?;
    capabilities::require(&runtime, CapabilityId::Xnack)?;
    let result = {
        let mut executor = runtime.executor.lock().await;
        send_stream_chunks(
            &mut executor,
            commands,
            0,
            add_count,
            translate_group_error,
            unknown_nack_fault,
            |released, error| partial_nack_fault(*released, error),
        )
        .await
    };
    // 第一块的「不认识这条命令」原样穿过 translate_group_error，在这里降级；之后的块失败已经是 nack_partial
    capabilities::guard(state, connection_id, &runtime, CapabilityId::Xnack, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::values::test_support::{
        arg_bytes, assert_cause_is_the_timeout, bulk, command_failed, ids, int_arg, write_fault,
    };

    #[test]
    fn xack_is_chunked_like_xdel_with_the_group_as_raw_bytes() {
        assert!(build_xack_chunks(b"events", b"g", &[]).unwrap().is_empty());
        let chunks = build_xack_chunks(b"events", &[0xff, 0x00], &ids(2_500)).unwrap();
        let sizes: Vec<usize> = chunks
            .iter()
            .map(|command| command.args_iter().count() - 3)
            .collect();
        assert_eq!(sizes, vec![1_000, 1_000, 500]);
        for command in &chunks {
            let args = arg_bytes(command);
            assert_eq!(
                args[..3],
                [b"XACK".to_vec(), b"events".to_vec(), vec![0xff, 0x00]]
            );
        }
        assert_eq!(
            write_fault(
                build_xack_chunks(b"events", b"g", &ids(10_001)).map(|_| redis::cmd("PING"))
            ),
            "redis.stream_too_many_ids"
        );
        let mut batch = ids(2);
        batch.push("5".into());
        assert_eq!(
            write_fault(build_xack_chunks(b"events", b"g", &batch).map(|_| redis::cmd("PING"))),
            "redis.stream_invalid_id"
        );
    }

    #[test]
    fn xclaim_puts_justid_at_the_end_of_every_chunk() {
        let chunks =
            build_xclaim_chunks(b"events", b"g", &[0x1f, 0x8b], 60_000, &ids(1_001)).unwrap();
        assert_eq!(chunks.len(), 2);
        for (command, count) in chunks.iter().zip([1_000, 1]) {
            let args = arg_bytes(command);
            assert_eq!(
                args[..5],
                [
                    b"XCLAIM".to_vec(),
                    b"events".to_vec(),
                    b"g".to_vec(),
                    vec![0x1f, 0x8b],
                    b"60000".to_vec()
                ]
            );
            // JUSTID 写在 ID 之后：不递增投递次数，见 build_xclaim_chunks
            assert_eq!(args.last().unwrap(), b"JUSTID");
            assert_eq!(args.len(), 5 + count + 1);
        }
        assert_eq!(arg_bytes(&chunks[1])[5], b"1000-0");
    }

    #[test]
    fn xclaim_refuses_an_empty_consumer_and_bad_ids() {
        assert_eq!(
            write_fault(
                build_xclaim_chunks(b"events", b"g", b"", 0, &ids(1)).map(|_| redis::cmd("PING"))
            ),
            "redis.stream_invalid_consumer"
        );
        assert_eq!(
            write_fault(
                build_xclaim_chunks(b"events", b"g", b"c", 0, &ids(10_001))
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_too_many_ids"
        );
        assert_eq!(
            write_fault(
                build_xclaim_chunks(b"events", b"g", b"c", 0, &["*".to_string()])
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_invalid_id"
        );
    }

    #[test]
    fn claimed_ids_are_read_in_order_and_a_malformed_reply_is_an_error() {
        let mut claimed = vec!["1-1".to_string()];
        absorb_claimed(
            &mut claimed,
            redis::Value::Array(vec![
                redis::Value::BulkString(b"2-1".to_vec()),
                redis::Value::BulkString(b"3-1".to_vec()),
            ]),
        )
        .unwrap();
        assert_eq!(claimed, ["1-1", "2-1", "3-1"]);
        absorb_claimed(&mut claimed, redis::Value::Array(Vec::new())).unwrap();
        absorb_claimed(&mut claimed, redis::Value::Nil).unwrap();
        assert_eq!(claimed.len(), 3);
        assert!(absorb_claimed(&mut claimed, redis::Value::Int(1)).is_err());
        assert!(absorb_claimed(
            &mut claimed,
            redis::Value::Array(vec![redis::Value::Array(Vec::new())])
        )
        .is_err());
    }

    #[test]
    fn ack_and_claim_failures_after_some_chunks_report_what_was_confirmed() {
        let ack = partial_ack_fault(1_000, command_failed("timed out")).payload();
        assert_eq!(ack.code, "redis.stream_ack_partial");
        assert_eq!(int_arg(&ack, "acked"), Some(1_000));
        assert_cause_is_the_timeout(&ack);

        let claim = partial_claim_fault(7, command_failed("timed out")).payload();
        assert_eq!(claim.code, "redis.stream_claim_partial");
        assert_eq!(int_arg(&claim, "claimed"), Some(7));
    }

    /* ── 恢复与清理（XAUTOCLAIM、XNACK） ──────────────── */

    #[test]
    fn xautoclaim_sends_count_and_justid_after_the_start() {
        let command = build_xautoclaim(b"events", &[0xff, b'g'], &[0x1f, 0x8b], 60_000, "0-0", 37);
        assert_eq!(
            arg_bytes(&command),
            [
                b"XAUTOCLAIM".to_vec(),
                b"events".to_vec(),
                vec![0xff, b'g'],
                vec![0x1f, 0x8b],
                b"60000".to_vec(),
                b"0-0".to_vec(),
                b"COUNT".to_vec(),
                b"37".to_vec(),
                b"JUSTID".to_vec()
            ]
        );
    }

    #[test]
    fn xautoclaim_refuses_an_empty_consumer_a_partial_start_and_a_bad_limit() {
        assert!(check_autoclaim(b"c", "0-0", 1).is_ok());
        assert!(check_autoclaim(b"c", "1700000000000-5", MAX_AUTOCLAIM_LIMIT).is_ok());
        let code = |result: AppResult<()>| result.expect_err("should fail").payload().code;
        assert_eq!(
            code(check_autoclaim(b"", "0-0", 10)),
            "redis.stream_invalid_consumer"
        );
        for bad in ["", "0", "-", "+", "(1-1", "1-", "abc"] {
            assert_eq!(
                code(check_autoclaim(b"c", bad, 10)),
                "redis.stream_invalid_id",
                "{bad:?}"
            );
        }
        for bad in [0, MAX_AUTOCLAIM_LIMIT + 1] {
            assert_eq!(
                code(check_autoclaim(b"c", "0-0", bad)),
                "redis.stream_invalid_count",
                "{bad}"
            );
        }
    }

    /// 7.0+ 三格（第三格是被清掉的悬空引用），6.2 两格；`JUSTID` 下第二格是一串 ID。
    #[test]
    fn xautoclaim_replies_have_two_or_three_parts() {
        let ids = |items: &[&[u8]]| redis::Value::Array(items.iter().map(|id| bulk(id)).collect());
        assert_eq!(
            parse_xautoclaim(redis::Value::Array(vec![
                bulk(b"3-1"),
                ids(&[b"1-1"]),
                ids(&[b"2-1"]),
            ]))
            .unwrap(),
            AutoclaimRound {
                next: "3-1".into(),
                claimed: vec!["1-1".into()],
                deleted: vec!["2-1".into()],
            }
        );
        assert_eq!(
            parse_xautoclaim(redis::Value::Array(vec![
                bulk(b"0-0"),
                ids(&[b"1-1", b"2-1"]),
            ]))
            .unwrap(),
            AutoclaimRound {
                next: "0-0".into(),
                claimed: vec!["1-1".into(), "2-1".into()],
                deleted: Vec::new(),
            }
        );
        // RESP3 下游标是 simple string 也认
        let simple = parse_xautoclaim(redis::Value::Array(vec![
            redis::Value::SimpleString("0-0".into()),
            ids(&[]),
            ids(&[]),
        ]))
        .unwrap();
        assert_eq!(simple.next, "0-0");

        for bad in [
            redis::Value::Nil,
            redis::Value::Array(vec![bulk(b"0-0")]),
            redis::Value::Array(vec![bulk(b"0-0"), ids(&[]), ids(&[]), ids(&[])]),
            redis::Value::Array(vec![redis::Value::Nil, ids(&[])]),
            // 不带 JUSTID 时第二格是整条消息，这里不该出现
            redis::Value::Array(vec![
                bulk(b"0-0"),
                redis::Value::Array(vec![redis::Value::Array(vec![bulk(b"1-1")])]),
            ]),
        ] {
            assert!(parse_xautoclaim(bad.clone()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_autoclaim_failure_after_some_rounds_reports_what_was_claimed() {
        let done = StreamAutoclaimResult {
            claimed: vec!["1-1".into(), "2-1".into()],
            deleted: vec!["3-1".into()],
            next: "4-1".into(),
        };
        let payload = partial_autoclaim_fault(&done, command_failed("timed out")).payload();
        assert_eq!(payload.code, "redis.stream_autoclaim_partial");
        assert_eq!(int_arg(&payload, "claimed"), Some(2));
        assert_eq!(int_arg(&payload, "cleaned"), Some(1));
        assert_cause_is_the_timeout(&payload);
    }

    #[test]
    fn xnack_writes_mode_then_ids_numids_in_every_chunk() {
        assert!(
            build_xnack_chunks(b"events", b"g", StreamNackMode::Fail, &[])
                .unwrap()
                .is_empty()
        );
        let chunks =
            build_xnack_chunks(b"events", &[0xff, b'g'], StreamNackMode::Fatal, &ids(1_001))
                .unwrap();
        assert_eq!(chunks.len(), 2);
        for (command, count) in chunks.iter().zip([1_000usize, 1]) {
            let args = arg_bytes(command);
            assert_eq!(
                args[..6],
                [
                    b"XNACK".to_vec(),
                    b"events".to_vec(),
                    vec![0xff, b'g'],
                    b"FATAL".to_vec(),
                    b"IDS".to_vec(),
                    count.to_string().into_bytes()
                ]
            );
            // 不带 RETRYCOUNT / FORCE：ID 之后什么都没有
            assert_eq!(args.len(), 6 + count);
        }
        assert_eq!(arg_bytes(&chunks[1])[6], b"1000-0");
        for (mode, token) in [
            (StreamNackMode::Silent, "SILENT"),
            (StreamNackMode::Fail, "FAIL"),
        ] {
            let command = &build_xnack_chunks(b"events", b"g", mode, &ids(1)).unwrap()[0];
            assert_eq!(arg_bytes(command)[3], token.as_bytes());
        }
        assert_eq!(
            write_fault(
                build_xnack_chunks(b"events", b"g", StreamNackMode::Silent, &ids(10_001))
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_too_many_ids"
        );
        assert_eq!(
            write_fault(
                build_xnack_chunks(b"events", b"g", StreamNackMode::Silent, &["5".to_string()])
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_invalid_id"
        );
    }

    #[test]
    fn nack_mode_deserializes_the_lowercase_wire_shape() {
        for (wire, mode) in [
            (r#""silent""#, StreamNackMode::Silent),
            (r#""fail""#, StreamNackMode::Fail),
            (r#""fatal""#, StreamNackMode::Fatal),
        ] {
            assert_eq!(serde_json::from_str::<StreamNackMode>(wire).unwrap(), mode);
        }
        assert!(serde_json::from_str::<StreamNackMode>(r#""FATAL""#).is_err());
        let payload = partial_nack_fault(3, command_failed("timed out")).payload();
        assert_eq!(payload.code, "redis.stream_nack_partial");
        assert_eq!(int_arg(&payload, "released"), Some(3));
    }

    /// 第一块超时：说出「可能已经释放」；不是中途失败（一条都没确认），原错误进 cause。
    #[test]
    fn an_unknown_first_nack_says_it_may_have_released() {
        let payload = unknown_nack_fault(command_failed("timed out")).payload();
        assert_eq!(payload.code, "redis.stream_nack_outcome_unknown");
        assert!(!payload.code.ends_with("_partial"));
        assert_cause_is_the_timeout(&payload);
    }
}

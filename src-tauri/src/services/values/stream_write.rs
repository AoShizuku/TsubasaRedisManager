use super::stream_groups::translate_group_error;
use super::{decode_arg, plain_string};
use crate::error::{AppError, AppResult, ErrorCode};
use crate::services::capabilities::{self, CapabilityId};
use crate::services::connection::writable_runtime;
use crate::services::executor::{command_name, RedisExecutor};
use crate::services::key_write::{MAX_INITIAL_BYTES, MAX_ROWS};
use crate::state::AppState;
use serde::{Deserialize, Serialize};

/* ── STREAM 写入 ──────────────────────────────────────── */

/// 带 ID 清单的写命令（`XDEL` / `XACK` / `XCLAIM` / `XNACK`）一次调用最多带的 ID 数。
/// 勾选只来自已加载的行，到这个量级已经是误操作，所以它们是命令而不是任务。
pub(super) const MAX_STREAM_BATCH_IDS: usize = 10_000;
/// 每条命令带的 ID 数：单条命令的参数越多，服务端单次阻塞越久。
const STREAM_ID_CHUNK: usize = 1_000;

/// 认得出的 Stream 错误：句子在前端词典，服务端的英文原话不透出
/// （认不出的仍走 `RedisCommandFailed`）。
pub(super) fn stream_fault(code: ErrorCode) -> AppError {
    AppError::coded(code).into()
}

/// `redis.stream_invalid_id`：`form` 决定句子说的是哪一种 ID。
pub(super) fn invalid_stream_id(form: &str, id: &str) -> AppError {
    AppError::coded(ErrorCode::StreamInvalidId)
        .arg("form", form)
        .arg("id", id)
        .into()
}

/// 只认纯十进制数字：`u64::from_str` 还收 `+5`，那不是界面上会出现的 ID 形态。
fn parse_decimal(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// 完整的 `<ms>-<seq>`。
pub(super) fn parse_stream_id(id: &str) -> Option<(u64, u64)> {
    let (ms, seq) = id.split_once('-')?;
    Some((parse_decimal(ms)?, parse_decimal(seq)?))
}

/// XADD 的一对字段。字段名与值都是任意字节，所以都走 base64。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamFieldInput {
    pub field_base64: String,
    pub value_base64: String,
}

/// 拼 `XADD`。字段允许重名（Redis 允许，新建 key 时也不去重）；行数与总字节的上限
/// 与新建 key 共用一份，追加一条消息和新建时写第一条是同一件事。
fn build_xadd(key: &[u8], id: &str, fields: &[StreamFieldInput]) -> AppResult<redis::Cmd> {
    if id != "*" && parse_stream_id(id).is_none() {
        return Err(invalid_stream_id("add", id));
    }
    if fields.is_empty() || fields.len() > MAX_ROWS {
        return Err(AppError::coded(ErrorCode::StreamInvalidFields)
            .arg("max", MAX_ROWS)
            .into());
    }
    let mut command = redis::cmd("XADD");
    command.arg(key).arg(id);
    let mut total = 0;
    for field in fields {
        for encoded in [&field.field_base64, &field.value_base64] {
            let bytes = decode_arg(encoded)?;
            total += bytes.len();
            if total > MAX_INITIAL_BYTES {
                return Err(AppError::coded(ErrorCode::StreamTooLarge)
                    .arg("limitMib", MAX_INITIAL_BYTES / 1024 / 1024)
                    .into());
            }
            command.arg(bytes);
        }
    }
    Ok(command)
}

/// 显式 ID 被拒的两条错误翻成人话，其余原样。
fn translate_xadd_error(error: AppError) -> AppError {
    if let AppError::RedisCommandFailed(detail) = &error {
        // 判据是 last-generated-id，被删掉的条目也推高过它 —— 用户手里只有表里看得到的 ID，
        // 不说清楚这一点，他会对着「明明比最大的那条大」的 ID 想不通
        if detail.contains("equal or smaller than the target stream top item") {
            return stream_fault(ErrorCode::StreamIdTooSmall);
        }
        if detail.contains("must be greater than 0-0") {
            return stream_fault(ErrorCode::StreamIdZero);
        }
    }
    error
}

/// XADD，返回新条目的 ID。
///
/// 不带 `NOMKSTREAM`：key 刚被别处删掉时会重新建出来，与 List 追加（`push_list_item`）一致。
pub async fn stream_add(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    id: &str,
    fields: &[StreamFieldInput],
) -> AppResult<String> {
    let key = key.as_ref();
    let command = build_xadd(key, id, fields)?;
    let runtime = writable_runtime(state, connection_id, "XADD").await?;
    let mut executor = runtime.executor.lock().await;
    let value = executor
        .query_raw(command)
        .await
        .map_err(translate_xadd_error)?;
    Ok(plain_string(Some(&value)))
}

/// 校验 ID 清单并按 `STREAM_ID_CHUNK` 切块。`operation` 进 `args`（`delete` / `ack` / `claim` /
/// `nack` / `ackDelete`），前端按它选整句。
/// 只收完整的 `<ms>-<seq>`：这些 ID 都来自表里的行，不完整说明拼错了，不让服务端去猜。
pub(super) fn stream_id_chunks<'a>(
    ids: &'a [String],
    operation: &str,
) -> AppResult<std::slice::Chunks<'a, String>> {
    if ids.len() > MAX_STREAM_BATCH_IDS {
        return Err(AppError::coded(ErrorCode::StreamTooManyIds)
            .arg("operation", operation)
            .arg("max", MAX_STREAM_BATCH_IDS)
            .arg("count", ids.len())
            .into());
    }
    if let Some(bad) = ids.iter().find(|id| parse_stream_id(id).is_none()) {
        return Err(invalid_stream_id("entry", bad));
    }
    Ok(ids.chunks(STREAM_ID_CHUNK))
}

/// 去掉重复的 ID，保留第一次出现的顺序。只用在回复是条数或 ID 清单的命令上：
/// `XNACK` 对同一个 ID 写几次就释放几次（`silent` 每次都把投递次数再减一、计数也算几次），
/// `XCLAIM … JUSTID` 把它在回复里列几次（e2e 实测 8.12）；`XACK` / `XDEL` 重复无害，一并去掉，
/// 条数才与「勾了几条」可比。逐 ID 回结局的 `XACKDEL` / `XDELEX` 不去重：结局按下标对应 `ids`。
pub(super) fn unique_ids(ids: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(ids.len());
    ids.iter()
        .filter(|id| seen.insert(id.as_str()))
        .cloned()
        .collect()
}

/// 校验并分块拼 `XDEL`。
fn build_xdel_chunks(key: &[u8], ids: &[String]) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "delete")?
        .map(|chunk| {
            let mut command = redis::cmd("XDEL");
            command.arg(key).arg(chunk);
            command
        })
        .collect())
}

/// 超时、断线：命令可能已经在服务端执行了，只是回复没回来。
fn outcome_unknown(error: &redis::RedisError) -> bool {
    error.is_io_error() || error.is_timeout() || error.is_connection_dropped()
}

/// 逐块发送同一个 key 上的分块命令，`absorb` 把每块的回复并进累计值 `done`。
/// 单 key，集群下每一块都落在同一个节点。
///
/// - 第一块就失败：什么都没确认，原样返回（经 `translate`）——权限、类型、组不存在这些分类
///   不能被「中途失败」吞掉。超时 / 断线时这一块仍可能已在服务端执行，所以前端失败后整体重读；
///   重复执行不是无害的命令（`XNACK`）再经 `unknown_first` 把这一点说出来。
/// - 之后的块失败：失败那一块同样可能已经执行，`partial` 只报已确认的部分。
///   回复形状不对也归这一种：命令已经执行了，只是说不清结果。
pub(super) async fn send_stream_chunks<T>(
    executor: &mut RedisExecutor,
    commands: Vec<redis::Cmd>,
    mut done: T,
    absorb: impl Fn(&mut T, redis::Value) -> AppResult<()>,
    translate: fn(AppError) -> AppError,
    unknown_first: fn(AppError) -> AppError,
    partial: impl FnOnce(&T, AppError) -> AppError,
) -> AppResult<T> {
    for (sent, command) in commands.into_iter().enumerate() {
        let name = command_name(&command);
        let error = match executor.query_raw_detailed(command).await {
            Ok(value) => match absorb(&mut done, value) {
                Ok(()) => continue,
                Err(error) => error,
            },
            Err(error) if sent == 0 => {
                let unknown = outcome_unknown(&error);
                let error = translate(AppError::from_redis(&name, &error));
                return Err(if unknown { unknown_first(error) } else { error });
            }
            Err(error) => translate(AppError::from_redis(&name, &error)),
        };
        return Err(partial(&done, error));
    }
    Ok(done)
}

/// 整数回复（`XDEL` / `XACK` 的条数）累加。
pub(super) fn add_count(total: &mut u64, value: redis::Value) -> AppResult<()> {
    *total += crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0);
    Ok(())
}

/// 已经有块成功之后的失败（`redis.stream_*_partial`）：`args` 只报已确认的部分，原错误进 `cause`。
pub(super) fn partial_stream_fault(
    code: ErrorCode,
    done: &[(&str, u64)],
    error: AppError,
) -> AppError {
    let mut fault = AppError::coded(code).cause(&error);
    for (name, value) in done {
        fault = fault.arg(name, *value);
    }
    fault.into()
}

/// XDEL 重复执行无害，重新加载后再删即可。
fn partial_delete_fault(deleted: u64, error: AppError) -> AppError {
    partial_stream_fault(
        ErrorCode::StreamDeletePartial,
        &[("deleted", deleted)],
        error,
    )
}

/// XDEL，返回实际删除数（不存在的、被并发删掉的不计）。
pub async fn stream_delete(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    ids: &[String],
) -> AppResult<u64> {
    let key = key.as_ref();
    let commands = build_xdel_chunks(key, &unique_ids(ids))?;
    if commands.is_empty() {
        return Ok(0);
    }
    let runtime = writable_runtime(state, connection_id, "XDEL").await?;
    let mut executor = runtime.executor.lock().await;
    send_stream_chunks(
        &mut executor,
        commands,
        0,
        add_count,
        std::convert::identity,
        std::convert::identity,
        |deleted, error| partial_delete_fault(*deleted, error),
    )
    .await
}

/// XTRIM 的两种方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamTrimStrategy {
    /// 保留最新 N 条。
    MaxLen,
    /// 删除 ID 小于阈值的条目。Redis 6.2 起，能力 `xtrimMinId`。
    MinId,
}

fn invalid_threshold(strategy: &str, threshold: &str) -> AppError {
    AppError::coded(ErrorCode::StreamInvalidThreshold)
        .arg("strategy", strategy)
        .arg("threshold", threshold)
        .into()
}

fn build_xtrim(
    key: &[u8],
    strategy: StreamTrimStrategy,
    threshold: &str,
    approximate: bool,
    policy: Option<StreamRefPolicy>,
) -> AppResult<redis::Cmd> {
    let mut command = redis::cmd("XTRIM");
    command.arg(key);
    match strategy {
        StreamTrimStrategy::MaxLen => {
            if parse_decimal(threshold).is_none() {
                return Err(invalid_threshold("maxLen", threshold));
            }
            command.arg("MAXLEN");
        }
        StreamTrimStrategy::MinId => {
            // 只写毫秒时服务端按 <ms>-0 处理
            if parse_decimal(threshold).is_none() && parse_stream_id(threshold).is_none() {
                return Err(invalid_threshold("minId", threshold));
            }
            command.arg("MINID");
        }
    }
    // 精确模式什么都不写，不写 `=`：`=` 与 MINID 同在 6.2 加入，Redis 5 / 6.0 的
    // `MAXLEN = N` 是语法错误；不带运算符本来就是精确裁剪
    if approximate {
        command.arg("~");
    }
    command.arg(threshold);
    // 策略写在阈值（与 LIMIT）之后，见 COMMAND DOCS；写在阈值前面服务端把它当成阈值，报「不是整数」
    if let Some(policy) = policy {
        command.arg(policy.token());
    }
    Ok(command)
}

/// XTRIM，返回删除数。删到 0 条 key 仍然在（Stream 不随清空消失）。
///
/// `policy` 是 8.2 的引用策略（能力 `streamRefPolicy`）；不给时不写，行为同 `keepRef`。
/// `acked` 下删除数只算真正删掉的：还有组没读到或没确认的条目跳过（不删，也不挡住后面的），
/// 所以裁剪之后长度可能仍大于保留条数（e2e 实测）。
pub async fn stream_trim(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    strategy: StreamTrimStrategy,
    threshold: &str,
    approximate: bool,
    policy: Option<StreamRefPolicy>,
) -> AppResult<u64> {
    let key = key.as_ref();
    let command = build_xtrim(key, strategy, threshold, approximate, policy)?;
    let runtime = writable_runtime(state, connection_id, "XTRIM").await?;
    let by_id = strategy == StreamTrimStrategy::MinId;
    if by_id {
        capabilities::require(&runtime, CapabilityId::XtrimMinId)?;
    }
    if policy.is_some() {
        capabilities::require(&runtime, CapabilityId::StreamRefPolicy)?;
    }
    let mut executor = runtime.executor.lock().await;
    let mut result = executor.query_raw(command).await;
    // 策略先认：两者都带时服务端只回一句 syntax error，而策略（8.2）比 MINID（6.2）新得多，
    // 能力判错时多半是它。策略的判据是 XDELEX 这条命令，在 XTRIM 里它却是参数，按参数的口径认
    if policy.is_some() {
        result = capabilities::guard_argument(
            state,
            connection_id,
            &runtime,
            CapabilityId::StreamRefPolicy,
            result,
        );
    }
    if by_id {
        result = capabilities::guard(
            state,
            connection_id,
            &runtime,
            CapabilityId::XtrimMinId,
            result,
        );
    }
    let value = result?;
    Ok(crate::services::redis_values::optional_value::<u64>(Some(&value)).unwrap_or(0))
}

/* ── STREAM：带引用策略的删除（XACKDEL、XDELEX，8.2） ── */

/// 删除条目时怎么处理各消费组 PEL 里对它的引用（`XACKDEL` / `XDELEX` / `XTRIM`，Redis 8.2 起）。
/// `XDEL` 与不带策略的 `XTRIM` 都是 `keepRef`：删了条目、PEL 里的引用悬空，消费者之后认领到的是空条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamRefPolicy {
    /// 删除条目，保留所有组 PEL 里的引用。
    KeepRef,
    /// 删除条目，并从所有组的 PEL 里移除对它的引用。
    DelRef,
    /// 只删除已被所有组读取并确认的条目；还有组没读到或没确认的留着。
    Acked,
}

impl StreamRefPolicy {
    fn token(self) -> &'static str {
        match self {
            StreamRefPolicy::KeepRef => "KEEPREF",
            StreamRefPolicy::DelRef => "DELREF",
            StreamRefPolicy::Acked => "ACKED",
        }
    }
}

/// 逐 ID 的结局，按回复码的**值**直译。两个命令的文档里回复码列出的顺序不同，按位置猜会译反。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamDeleteOutcome {
    /// 1：删掉了（`XACKDEL` 是确认并删掉了）。
    Deleted,
    /// -1：`XDELEX` 是流里没有这个 ID；`XACKDEL` 是这个组的 PEL 里没有它（流里有也一样）——
    /// 既没确认也没删。组不存在时 `XACKDEL` 也是逐个回 -1，不报 `NOGROUP`（e2e 实测）。
    Missing,
    /// 2：`acked` 下还有组没读到或没确认，条目留着（`XACKDEL` 已经从这个组的 PEL 里确认掉了）。
    Referenced,
}

fn malformed_outcomes(command: &str, what: &str) -> AppError {
    AppError::RedisCommandFailed(format!("{command} reply is malformed: {what}"))
}

/// 一块的逐 ID 回复并进累计。这一块的 ID 数是 `min(STREAM_ID_CHUNK, 余量)`：块按
/// `stream_id_chunks` 的顺序发，前面每一块都恰好并进了自己的格数。格数不符、认不出的码整块报错
/// （中途失败）——少一格、多一格，后面每一个 ID 的结局都会错位。
fn absorb_outcomes(
    outcomes: &mut Vec<StreamDeleteOutcome>,
    value: redis::Value,
    total: usize,
    command: &str,
) -> AppResult<()> {
    let expected = STREAM_ID_CHUNK.min(total - outcomes.len());
    let redis::Value::Array(items) = value else {
        return Err(malformed_outcomes(command, "not an array"));
    };
    if items.len() != expected {
        return Err(malformed_outcomes(
            command,
            &format!("{} replies for {expected} IDs", items.len()),
        ));
    }
    let chunk = items
        .iter()
        .map(|item| match item {
            redis::Value::Int(1) => Ok(StreamDeleteOutcome::Deleted),
            redis::Value::Int(-1) => Ok(StreamDeleteOutcome::Missing),
            redis::Value::Int(2) => Ok(StreamDeleteOutcome::Referenced),
            other => Err(malformed_outcomes(
                command,
                &format!("unexpected code {other:?}"),
            )),
        })
        .collect::<AppResult<Vec<_>>>()?;
    outcomes.extend(chunk);
    Ok(())
}

/// 校验并分块拼 `XACKDEL key group POLICY IDS n id…`。策略总是写出来（`keepRef` 也写），
/// 与界面上摆出的命令形状一致。
fn build_xackdel_chunks(
    key: &[u8],
    group: &[u8],
    policy: StreamRefPolicy,
    ids: &[String],
) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "ackDelete")?
        .map(|chunk| {
            let mut command = redis::cmd("XACKDEL");
            command
                .arg(key)
                .arg(group)
                .arg(policy.token())
                .arg("IDS")
                .arg(chunk.len())
                .arg(chunk);
            command
        })
        .collect())
}

/// 校验并分块拼 `XDELEX key POLICY IDS n id…`。
fn build_xdelex_chunks(
    key: &[u8],
    policy: StreamRefPolicy,
    ids: &[String],
) -> AppResult<Vec<redis::Cmd>> {
    Ok(stream_id_chunks(ids, "delete")?
        .map(|chunk| {
            let mut command = redis::cmd("XDELEX");
            command
                .arg(key)
                .arg(policy.token())
                .arg("IDS")
                .arg(chunk.len())
                .arg(chunk);
            command
        })
        .collect())
}

/// 中途失败只报已确认的部分。两条命令重复执行都无害：已经删掉（或已经确认掉）的第二次回 -1。
fn partial_outcomes_fault(
    code: ErrorCode,
    outcomes: &[StreamDeleteOutcome],
    error: AppError,
) -> AppError {
    let deleted = outcomes
        .iter()
        .filter(|outcome| **outcome == StreamDeleteOutcome::Deleted)
        .count();
    partial_stream_fault(
        code,
        &[
            ("processed", outcomes.len() as u64),
            ("deleted", deleted as u64),
        ],
        error,
    )
}

/// XACKDEL：在这个组里确认这些消息，并按 `policy` 删除条目。逐 ID 回结局，顺序同 `ids`。
///
/// 组或 key 不存在时不报错，逐个回 `missing`（同 `XACK` 回 0）；前端成功后重读组表才认得出来。
/// 一次至多 `MAX_STREAM_BATCH_IDS` 个，分块与中途失败同 `XACK`。依赖能力 `xackdel`。
pub async fn stream_ack_delete(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    group_base64: &str,
    ids: &[String],
    policy: StreamRefPolicy,
) -> AppResult<Vec<StreamDeleteOutcome>> {
    let key = key.as_ref();
    let group = decode_arg(group_base64)?;
    let commands = build_xackdel_chunks(key, &group, policy, ids)?;
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let runtime = writable_runtime(state, connection_id, "XACKDEL").await?;
    capabilities::require(&runtime, CapabilityId::Xackdel)?;
    let total = ids.len();
    let result = {
        let mut executor = runtime.executor.lock().await;
        send_stream_chunks(
            &mut executor,
            commands,
            Vec::with_capacity(total),
            |outcomes, value| absorb_outcomes(outcomes, value, total, "XACKDEL"),
            translate_group_error,
            std::convert::identity,
            |outcomes, error| {
                partial_outcomes_fault(ErrorCode::StreamAckDeletePartial, outcomes, error)
            },
        )
        .await
    };
    // 第一块的「不认识这条命令」原样穿过 translate_group_error，在这里降级
    capabilities::guard(
        state,
        connection_id,
        &runtime,
        CapabilityId::Xackdel,
        result,
    )
}

/// XDELEX：按 `policy` 删除条目。逐 ID 回结局，顺序同 `ids`。key 不存在时逐个回 `missing`。
///
/// 一次至多 `MAX_STREAM_BATCH_IDS` 个，分块与中途失败同 `XDEL`。依赖能力 `streamRefPolicy`。
pub async fn stream_delete_ex(
    state: &AppState,
    connection_id: &str,
    key: impl AsRef<[u8]>,
    ids: &[String],
    policy: StreamRefPolicy,
) -> AppResult<Vec<StreamDeleteOutcome>> {
    let key = key.as_ref();
    let commands = build_xdelex_chunks(key, policy, ids)?;
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let runtime = writable_runtime(state, connection_id, "XDELEX").await?;
    capabilities::require(&runtime, CapabilityId::StreamRefPolicy)?;
    let total = ids.len();
    let result = {
        let mut executor = runtime.executor.lock().await;
        send_stream_chunks(
            &mut executor,
            commands,
            Vec::with_capacity(total),
            |outcomes, value| absorb_outcomes(outcomes, value, total, "XDELEX"),
            std::convert::identity,
            std::convert::identity,
            |outcomes, error| {
                partial_outcomes_fault(ErrorCode::StreamDeleteExPartial, outcomes, error)
            },
        )
        .await
    };
    capabilities::guard(
        state,
        connection_id,
        &runtime,
        CapabilityId::StreamRefPolicy,
        result,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::values::test_support::{
        arg_bytes, assert_cause_is_the_timeout, command_failed, ids, int_arg, write_fault,
    };
    use base64::engine::general_purpose;

    /* ── Stream 写入 ──────────────────────────────────── */

    fn field(name: &[u8], value: &[u8]) -> StreamFieldInput {
        use base64::Engine;
        StreamFieldInput {
            field_base64: general_purpose::STANDARD.encode(name),
            value_base64: general_purpose::STANDARD.encode(value),
        }
    }

    #[test]
    fn stream_ids_are_two_decimal_u64s() {
        assert_eq!(
            parse_stream_id("1700000000000-0"),
            Some((1_700_000_000_000, 0))
        );
        assert_eq!(
            parse_stream_id("18446744073709551615-18446744073709551615"),
            Some((u64::MAX, u64::MAX))
        );
        for id in [
            "",
            "*",
            "-",
            "+",
            "5",
            "5-",
            "-5",
            "5-*",
            "+5-1",
            "5-+1",
            " 5-1",
            "5-1 ",
            "5-1-2",
            "18446744073709551616-0",
        ] {
            assert_eq!(parse_stream_id(id), None, "{id:?}");
        }
    }

    #[test]
    fn xadd_keeps_duplicate_fields_in_order() {
        let command = build_xadd(b"events", "*", &[field(b"a", b"1"), field(b"a", b"2")])
            .expect("duplicates are legal");
        let expected: Vec<&[u8]> = vec![b"XADD", b"events", b"*", b"a", b"1", b"a", b"2"];
        assert_eq!(arg_bytes(&command), expected);
        assert!(build_xadd(b"events", "1700000000000-5", &[field(b"a", b"1")]).is_ok());
    }

    #[test]
    fn xadd_refuses_bad_ids_and_field_counts_before_any_connection() {
        let one = [field(b"a", b"1")];
        for id in ["", "5", "5-*", "abc", "-", "$"] {
            assert_eq!(
                write_fault(build_xadd(b"events", id, &one)),
                "redis.stream_invalid_id",
                "{id:?}"
            );
        }
        assert_eq!(
            write_fault(build_xadd(b"events", "*", &[])),
            "redis.stream_invalid_fields"
        );
        let too_many: Vec<_> = (0..=MAX_ROWS).map(|_| field(b"a", b"1")).collect();
        assert_eq!(
            write_fault(build_xadd(b"events", "*", &too_many)),
            "redis.stream_invalid_fields"
        );
        let half = vec![0u8; MAX_INITIAL_BYTES / 2];
        assert_eq!(
            write_fault(build_xadd(
                b"events",
                "*",
                &[field(b"a", &half), field(b"b", &half)]
            )),
            "redis.stream_too_large"
        );
    }

    /// 两条原文取自 Redis 7 / Redis 5 的真实回复。
    #[test]
    fn xadd_id_errors_are_translated_and_others_pass_through() {
        let too_small = translate_xadd_error(command_failed(
            "The ID specified in XADD is equal or smaller than the target stream top item- ERR",
        ))
        .payload();
        assert_eq!(too_small.code, "redis.stream_id_too_small");
        assert_eq!(too_small.detail, None, "英文原话不透出");

        let zero = translate_xadd_error(command_failed(
            "ERR The ID specified in XADD must be greater than 0-0",
        ))
        .payload();
        assert_eq!(zero.code, "redis.stream_id_zero");

        let wrong_type = translate_xadd_error(command_failed(
            "WRONGTYPE Operation against a key holding the wrong kind of value",
        ));
        assert!(matches!(wrong_type, AppError::RedisCommandFailed(_)));
        let denied = translate_xadd_error(AppError::PermissionDenied {
            command: Some("XADD".into()),
            detail: "NOPERM".into(),
        });
        assert!(matches!(denied, AppError::PermissionDenied { .. }));
    }

    #[test]
    fn xdel_is_sent_in_chunks_of_a_thousand() {
        assert!(build_xdel_chunks(b"events", &[]).unwrap().is_empty());
        let chunks = build_xdel_chunks(b"events", &ids(2_500)).unwrap();
        let sizes: Vec<usize> = chunks
            .iter()
            .map(|command| command.args_iter().count() - 2)
            .collect();
        assert_eq!(sizes, vec![1_000, 1_000, 500]);
        // 每一块都是完整的 `XDEL key id…`，不是把 key 只放在第一块
        for command in &chunks {
            let mut args = command.args_iter();
            assert!(matches!(args.next(), Some(redis::Arg::Simple(b"XDEL"))));
            assert!(matches!(args.next(), Some(redis::Arg::Simple(b"events"))));
        }
        assert_eq!(
            build_xdel_chunks(b"events", &ids(10_000)).unwrap().len(),
            10
        );
    }

    #[test]
    fn xdel_refuses_partial_ids_and_oversized_batches() {
        assert_eq!(
            write_fault(build_xdel_chunks(b"events", &ids(10_001)).map(|_| redis::cmd("PING"))),
            "redis.stream_too_many_ids"
        );
        for bad in ["5", "*", "-", "+", "5-x", ""] {
            let mut batch = ids(3);
            batch.push(bad.into());
            assert_eq!(
                write_fault(build_xdel_chunks(b"events", &batch).map(|_| redis::cmd("PING"))),
                "redis.stream_invalid_id",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_failure_after_some_chunks_reports_what_was_confirmed() {
        let payload = partial_delete_fault(1_000, command_failed("timed out")).payload();
        assert_eq!(payload.code, "redis.stream_delete_partial");
        assert_eq!(int_arg(&payload, "deleted"), Some(1_000));
        assert_cause_is_the_timeout(&payload);
    }

    #[test]
    fn duplicate_ids_are_dropped_keeping_the_first_occurrence_order() {
        let list = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let ids = list(&["3-1", "1-1", "3-1", "2-1", "1-1"]);
        assert_eq!(unique_ids(&ids), list(&["3-1", "1-1", "2-1"]));
        assert!(unique_ids(&[]).is_empty());
    }

    #[test]
    fn only_io_and_timeouts_leave_the_outcome_unknown() {
        let timeout = redis::RedisError::from(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "timed out",
        ));
        assert!(outcome_unknown(&timeout));
        let dropped = redis::RedisError::from(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "reset",
        ));
        assert!(outcome_unknown(&dropped));
        let refused = redis::RedisError::from((redis::ErrorKind::Client, "client side"));
        assert!(!outcome_unknown(&refused));
    }

    #[test]
    fn trim_strategy_deserializes_the_camel_case_wire_shape() {
        let strategy: StreamTrimStrategy = serde_json::from_str(r#""maxLen""#).unwrap();
        assert_eq!(strategy, StreamTrimStrategy::MaxLen);
        let strategy: StreamTrimStrategy = serde_json::from_str(r#""minId""#).unwrap();
        assert_eq!(strategy, StreamTrimStrategy::MinId);
        assert!(serde_json::from_str::<StreamTrimStrategy>(r#""MAXLEN""#).is_err());
    }

    fn trim_args(strategy: StreamTrimStrategy, threshold: &str, approximate: bool) -> Vec<String> {
        trim_args_with(strategy, threshold, approximate, None)
    }

    fn trim_args_with(
        strategy: StreamTrimStrategy,
        threshold: &str,
        approximate: bool,
        policy: Option<StreamRefPolicy>,
    ) -> Vec<String> {
        let command = build_xtrim(b"events", strategy, threshold, approximate, policy)
            .expect("command should build");
        arg_bytes(&command)
            .into_iter()
            .map(|bytes| String::from_utf8(bytes).unwrap())
            .collect()
    }

    /// 精确模式不写 `=`：Redis 5 / 6.0 的 `MAXLEN = N` 是语法错误。
    #[test]
    fn xtrim_writes_tilde_only_when_approximate() {
        assert_eq!(
            trim_args(StreamTrimStrategy::MaxLen, "100", false),
            ["XTRIM", "events", "MAXLEN", "100"]
        );
        assert_eq!(
            trim_args(StreamTrimStrategy::MaxLen, "0", true),
            ["XTRIM", "events", "MAXLEN", "~", "0"]
        );
        assert_eq!(
            trim_args(StreamTrimStrategy::MinId, "1700000000000-5", false),
            ["XTRIM", "events", "MINID", "1700000000000-5"]
        );
        assert_eq!(
            trim_args(StreamTrimStrategy::MinId, "1700000000000", true),
            ["XTRIM", "events", "MINID", "~", "1700000000000"]
        );
    }

    /// 策略写在阈值之后（实测写在前面服务端把它当成阈值）；不给就不写，老服务端照常能裁。
    #[test]
    fn xtrim_writes_the_ref_policy_after_the_threshold() {
        assert_eq!(
            trim_args_with(
                StreamTrimStrategy::MaxLen,
                "100",
                false,
                Some(StreamRefPolicy::Acked)
            ),
            ["XTRIM", "events", "MAXLEN", "100", "ACKED"]
        );
        assert_eq!(
            trim_args_with(
                StreamTrimStrategy::MinId,
                "5-1",
                true,
                Some(StreamRefPolicy::DelRef)
            ),
            ["XTRIM", "events", "MINID", "~", "5-1", "DELREF"]
        );
        assert_eq!(
            trim_args_with(
                StreamTrimStrategy::MaxLen,
                "0",
                false,
                Some(StreamRefPolicy::KeepRef)
            ),
            ["XTRIM", "events", "MAXLEN", "0", "KEEPREF"]
        );
    }

    #[test]
    fn ref_policy_deserializes_the_camel_case_wire_shape() {
        for (wire, policy) in [
            (r#""keepRef""#, StreamRefPolicy::KeepRef),
            (r#""delRef""#, StreamRefPolicy::DelRef),
            (r#""acked""#, StreamRefPolicy::Acked),
        ] {
            assert_eq!(
                serde_json::from_str::<StreamRefPolicy>(wire).unwrap(),
                policy
            );
        }
        assert!(serde_json::from_str::<StreamRefPolicy>(r#""KEEPREF""#).is_err());
        assert_eq!(
            serde_json::to_string(&[
                StreamDeleteOutcome::Deleted,
                StreamDeleteOutcome::Missing,
                StreamDeleteOutcome::Referenced
            ])
            .unwrap(),
            r#"["deleted","missing","referenced"]"#
        );
    }

    #[test]
    fn xackdel_and_xdelex_write_policy_then_ids_numids_in_every_chunk() {
        assert!(
            build_xackdel_chunks(b"events", b"g", StreamRefPolicy::KeepRef, &[])
                .unwrap()
                .is_empty()
        );
        let chunks = build_xackdel_chunks(
            b"events",
            &[0xff, b'g'],
            StreamRefPolicy::Acked,
            &ids(1_001),
        )
        .unwrap();
        assert_eq!(chunks.len(), 2);
        for (command, count) in chunks.iter().zip([1_000usize, 1]) {
            let args = arg_bytes(command);
            assert_eq!(
                args[..6],
                [
                    b"XACKDEL".to_vec(),
                    b"events".to_vec(),
                    vec![0xff, b'g'],
                    b"ACKED".to_vec(),
                    b"IDS".to_vec(),
                    count.to_string().into_bytes()
                ]
            );
            assert_eq!(args.len(), 6 + count);
        }
        assert_eq!(arg_bytes(&chunks[1])[6], b"1000-0");

        let chunks = build_xdelex_chunks(b"events", StreamRefPolicy::DelRef, &ids(1_001)).unwrap();
        assert_eq!(chunks.len(), 2);
        for (command, count) in chunks.iter().zip([1_000usize, 1]) {
            let args = arg_bytes(command);
            assert_eq!(
                args[..5],
                [
                    b"XDELEX".to_vec(),
                    b"events".to_vec(),
                    b"DELREF".to_vec(),
                    b"IDS".to_vec(),
                    count.to_string().into_bytes()
                ]
            );
            assert_eq!(args.len(), 5 + count);
        }
        let keep = &build_xdelex_chunks(b"events", StreamRefPolicy::KeepRef, &ids(1)).unwrap()[0];
        assert_eq!(arg_bytes(keep)[2], b"KEEPREF");

        for result in [
            build_xackdel_chunks(b"events", b"g", StreamRefPolicy::KeepRef, &ids(10_001)),
            build_xdelex_chunks(b"events", StreamRefPolicy::KeepRef, &ids(10_001)),
        ] {
            assert_eq!(
                write_fault(result.map(|_| redis::cmd("PING"))),
                "redis.stream_too_many_ids"
            );
        }
        assert_eq!(
            write_fault(
                build_xdelex_chunks(b"events", StreamRefPolicy::KeepRef, &["5".to_string()])
                    .map(|_| redis::cmd("PING"))
            ),
            "redis.stream_invalid_id"
        );
    }

    /// 按码值译，不按位置；格数不符、认不出的码整块报错，已并进的不动。
    #[test]
    fn delete_outcomes_are_translated_by_code_value() {
        let codes = |values: &[i64]| {
            redis::Value::Array(values.iter().map(|code| redis::Value::Int(*code)).collect())
        };
        let mut outcomes = Vec::new();
        absorb_outcomes(&mut outcomes, codes(&[2, -1, 1]), 3, "XDELEX").unwrap();
        assert_eq!(
            outcomes,
            [
                StreamDeleteOutcome::Referenced,
                StreamDeleteOutcome::Missing,
                StreamDeleteOutcome::Deleted
            ]
        );

        let mut outcomes = Vec::new();
        for bad in [
            codes(&[1, 0]),
            codes(&[1, 3]),
            codes(&[1]),
            codes(&[1, 1, 1]),
        ] {
            let error = absorb_outcomes(&mut outcomes, bad, 2, "XACKDEL").unwrap_err();
            assert!(
                matches!(error, AppError::RedisCommandFailed(_)),
                "{error:?}"
            );
            assert!(outcomes.is_empty());
        }
        assert!(absorb_outcomes(&mut outcomes, redis::Value::Int(1), 1, "XDELEX").is_err());

        // 第二块的格数是余量：1001 个 ID 的第二块只有 1 格
        let mut outcomes = vec![StreamDeleteOutcome::Deleted; STREAM_ID_CHUNK];
        absorb_outcomes(&mut outcomes, codes(&[-1]), STREAM_ID_CHUNK + 1, "XDELEX").unwrap();
        assert_eq!(outcomes.last(), Some(&StreamDeleteOutcome::Missing));
        assert!(
            absorb_outcomes(&mut outcomes, codes(&[1]), STREAM_ID_CHUNK + 1, "XDELEX").is_err()
        );
    }

    #[test]
    fn a_ref_delete_failure_after_some_chunks_reports_what_was_done() {
        let done = [
            StreamDeleteOutcome::Deleted,
            StreamDeleteOutcome::Referenced,
            StreamDeleteOutcome::Deleted,
        ];
        let payload = partial_outcomes_fault(
            ErrorCode::StreamAckDeletePartial,
            &done,
            command_failed("timed out"),
        )
        .payload();
        assert_eq!(payload.code, "redis.stream_ack_delete_partial");
        assert_eq!(int_arg(&payload, "processed"), Some(3));
        assert_eq!(int_arg(&payload, "deleted"), Some(2));
        assert_cause_is_the_timeout(&payload);
    }

    #[test]
    fn xtrim_refuses_thresholds_of_the_wrong_shape() {
        for (strategy, threshold) in [
            (StreamTrimStrategy::MaxLen, "-1"),
            (StreamTrimStrategy::MaxLen, "1.5"),
            (StreamTrimStrategy::MaxLen, ""),
            (StreamTrimStrategy::MaxLen, "5-1"),
            (StreamTrimStrategy::MaxLen, "18446744073709551616"),
            (StreamTrimStrategy::MinId, ""),
            (StreamTrimStrategy::MinId, "*"),
            (StreamTrimStrategy::MinId, "5-"),
            (StreamTrimStrategy::MinId, "abc"),
        ] {
            assert_eq!(
                write_fault(build_xtrim(b"events", strategy, threshold, false, None)),
                "redis.stream_invalid_threshold",
                "{strategy:?} {threshold:?}"
            );
        }
    }
}

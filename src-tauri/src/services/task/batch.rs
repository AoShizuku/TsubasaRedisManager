use super::context::{
    require_session_runtime, spawn_task, BatchTtlProgress, TaskCounts, TaskCtx, TaskEventSink,
};
use super::scan::normalize_scan_count;
use super::scan_page::scan_page_with_nodes_for_connection;
use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{TaskNotice, TtlCondition, TtlMode};
use crate::services::capabilities::{self, CapabilityId};
use crate::services::executor::{PipelineTarget, RedisExecutor};
use crate::services::{redis_values, values};
use crate::state::AppState;

pub async fn start_batch_delete_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    options: crate::models::BatchDeleteTaskOptions,
) -> AppResult<crate::models::TaskStarted> {
    let dry_run = options.dry_run.unwrap_or(false);

    let connection_name = {
        let sessions = state.sessions.lock().await;
        let session = sessions
            .get(&connection_id)
            .ok_or_else(|| AppError::ConnectionNotFound(connection_id.clone()))?;
        // 试算不删任何东西，只读会话上照样能跑 —— 「我不敢直接删，先看看有多少个」
        // 正是只读连接上会做的事。拒绝的是写，不是这个任务。与批量 TTL 一致。
        if session.readonly && !dry_run {
            return Err(AppError::ReadonlyWriteRejected("DEL".into()));
        }
        session.connection_name.clone()
    };

    let explicit_keys = redis_values::decode_keys(&options.keys_base64)?;
    let patterns = batch_patterns(&options.patterns);

    if explicit_keys.is_empty() && patterns.is_empty() {
        return Err(AppError::TaskInvalidRequest(
            "Batch delete requires keys or patterns".into(),
        ));
    }

    let run = BatchDeleteRun {
        explicit_keys,
        patterns,
        dry_run,
        scan_count: normalize_scan_count(options.count),
    };
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        batch_task_type("batch_delete", dry_run),
        vec![],
        move |ctx| run_batch_delete_task(ctx, run),
    )
    .await
}

pub async fn start_batch_ttl_task(
    sink: TaskEventSink,
    state: &AppState,
    connection_id: String,
    options: crate::models::BatchTtlTaskOptions,
) -> AppResult<crate::models::TaskStarted> {
    let dry_run = options.dry_run.unwrap_or(false);
    let spec = TtlSpec {
        mode: options.mode,
        value: options.value,
        condition: options.condition,
    };
    validate_ttl_spec(&spec, current_unix_seconds())?;

    let connection_name = {
        let sessions = state.sessions.lock().await;
        let session = sessions
            .get(&connection_id)
            .ok_or_else(|| AppError::ConnectionNotFound(connection_id.clone()))?;
        // 试算不写任何东西，只读会话上照样能跑 —— 「我不敢直接改，先看看影响多少」
        // 正是只读连接上会做的事。拒绝的是写，不是这个任务。
        if session.readonly && !dry_run {
            return Err(AppError::ReadonlyWriteRejected(
                values::ttl_command_name(spec.mode).into(),
            ));
        }
        // 条件区在界面上按同一项能力置灰，这里是后端一侧的同一条规则。
        // 试算也拦：带着一个服务端不认的条件去试算，量出来的数字对应不上任何真实执行。
        if spec.condition.is_some() {
            capabilities::require(&session.runtime, CapabilityId::ExpireConditions)?;
        }
        session.connection_name.clone()
    };

    let explicit_keys = redis_values::decode_keys(&options.keys_base64)?;
    let patterns = batch_patterns(&options.patterns);

    if explicit_keys.is_empty() && patterns.is_empty() {
        return Err(AppError::TaskInvalidRequest(
            "Batch TTL requires keys or patterns".into(),
        ));
    }

    let run = BatchTtlRun {
        explicit_keys,
        patterns,
        spec,
        dry_run,
        scan_count: normalize_scan_count(options.count),
    };
    spawn_task(
        sink,
        state,
        connection_id,
        connection_name,
        batch_task_type("batch_ttl", dry_run),
        vec![],
        move |ctx| run_batch_ttl_task(ctx, run),
    )
    .await
}

struct BatchDeleteRun {
    explicit_keys: Vec<Vec<u8>>,
    patterns: Vec<String>,
    dry_run: bool,
    scan_count: usize,
}

struct BatchTtlRun {
    explicit_keys: Vec<Vec<u8>>,
    patterns: Vec<String>,
    spec: TtlSpec,
    dry_run: bool,
    scan_count: usize,
}

/// 要设的 TTL。三种模式与 `doc/frontend/ttl.md`「三个模式直接对应三条命令」一一对应。
///
/// 与下面的 `apply_ttl_batch` / `apply_ttl_for_connection` 一样是 `pub` 的 ——
/// e2e 直接驱动真正接触服务端的这一层（`scan_one_page` 是同样的先例）。
/// 「真实服务端回什么形状」、集群下打给了哪个节点，只有在那里才测得到。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TtlSpec {
    pub mode: TtlMode,
    pub value: Option<i64>,
    pub condition: Option<TtlCondition>,
}

/// 批量 TTL 的分块大小。
///
/// 批量删除用 5000，因为那是**一条** `DEL` 的 5000 个参数。TTL 没有 `MEXPIRE`，
/// 一 key 一条命令，5000 条独立命令的请求体积与服务端解析开销高一个量级，
/// 回包却只是 5000 个 integer。1000 在往返次数与单批体积之间更平。
const BATCH_TTL_CHUNK: usize = 1000;

/// 一条 TTL 命令的结局。
///
/// `EXPIRE` / `PERSIST` 返回 1 表示真的改了，返回 0 表示没改 —— key 不存在、
/// 条件不满足、或者 `PERSIST` 时它本来就没有 TTL。**0 既不是成功也不是失败**，
/// 混进任何一边都会让界面上的数字对不上，见 `doc/backend/tasks.md`「进度口径」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TtlReplyOutcome {
    Changed,
    Unchanged,
    Failed,
}

impl TaskCounts {
    fn record_ttl_reply(&mut self, outcome: TtlReplyOutcome) {
        match outcome {
            TtlReplyOutcome::Changed => self.succeed(),
            TtlReplyOutcome::Failed => self.fail(),
            // 「未变更」不单独记 —— `TaskStatusSnapshot` 只有三个计数，
            // 不为一个任务加字段去污染所有任务。前端算
            // `processed - succeeded - failed` 得到它。
            TtlReplyOutcome::Unchanged => self.skip(),
        }
    }
}

/// 批量删除的分块大小：**一条** `DEL` 的参数个数。
///
/// 单机（以及集群下跨槽位、只能逐 key 的显式列表）走这条。5000 个参数换一次
/// 往返、一个 integer 回包，非常划算 —— 与 `BATCH_TTL_CHUNK` 那 1000 的差别
/// 不在数量而在**形状**：那边没有 `MEXPIRE`，一 key 一条命令。
const BATCH_DELETE_CHUNK: usize = 5000;

/// 集群下按节点 pipeline 那条路的分块大小。
///
/// 形状变了：不是「一条命令 5000 个参数」，而是 5000 条独立的单 key `DEL`
/// （为什么不能合成一条，见 `delete_key_chunk`）。5000 条独立命令的请求体积与
/// 服务端解析开销比前者高一个量级，回包却只是 5000 个 integer —— 与
/// `BATCH_TTL_CHUNK` 同理，1000 在往返次数与单批体积之间更平。
const BATCH_DELETE_CLUSTER_CHUNK: usize = 1000;

/// 这一批该切多大，取决于它会以什么形状发出去。
///
/// 有落点 = 集群下分节点扫回来的一批 = pipeline of 单 key `DEL`。
/// 没落点 = 单机的一条多 key `DEL`，或集群下跨槽位的逐 key 串行 ——
/// 后者切多大只影响进度上报与取消检查点的粒度。
fn batch_delete_chunk_size(has_node: bool) -> usize {
    if has_node {
        BATCH_DELETE_CLUSTER_CHUNK
    } else {
        BATCH_DELETE_CHUNK
    }
}

/// 删掉一块的计数：块里每个 key 都算尝试过，`DEL` 回的数是真删掉的。
fn deleted_counts(chunk_len: usize, deleted: u64) -> TaskCounts {
    TaskCounts {
        processed: chunk_len as u64,
        succeeded: deleted,
        failed: 0,
    }
}

async fn run_batch_delete_task(ctx: TaskCtx, run: BatchDeleteRun) {
    let BatchDeleteRun {
        explicit_keys,
        patterns,
        dry_run,
        scan_count,
    } = run;
    let mut progress = TaskCounts::default();

    // 勾选来的显式列表。集群下它跨槽位，没有统一落点 —— 传 `None`，
    // `delete_key_chunk` 据此退化成逐 key。
    for chunk in explicit_keys.chunks(batch_delete_chunk_size(false)) {
        if ctx.stop_if_cancelled().await {
            return;
        }

        match delete_chunk_for_connection(&ctx.state, &ctx.connection_id, chunk, None, dry_run)
            .await
        {
            Ok(count) => {
                progress.add(deleted_counts(chunk.len(), count));
                ctx.report(progress, vec![]).await;
            }
            Err(error) => {
                ctx.fail(&error).await;
                return;
            }
        }
    }

    for pattern in patterns {
        let mut cursor = "0".to_string();
        loop {
            if ctx.stop_if_cancelled().await {
                return;
            }

            // 分节点扫描，**把落点留住**。拍平就丢了，集群下每个 chunk 只能退化成
            // 逐 key 一次往返 —— 树右键一个百万级前缀时那是不可用的。
            // 见 `doc/backend/cluster.md`「批量写：按节点整批或逐 key」。
            let page = scan_page_with_nodes_for_connection(
                &ctx.state,
                &ctx.connection_id,
                &cursor,
                Some(&pattern),
                scan_count,
            )
            .await;

            if ctx.stop_if_cancelled().await {
                return;
            }

            let page = match page {
                Ok(page) => page,
                Err(error) => {
                    ctx.fail(&error).await;
                    return;
                }
            };

            for batch in &page.batches {
                // 集群下这一批全部来自同一个节点，整批打给它是安全的。
                let node = batch
                    .node
                    .as_ref()
                    .map(|(host, port)| (host.as_str(), *port));
                for chunk in batch.keys.chunks(batch_delete_chunk_size(node.is_some())) {
                    if ctx.stop_if_cancelled().await {
                        return;
                    }

                    match delete_chunk_for_connection(
                        &ctx.state,
                        &ctx.connection_id,
                        chunk,
                        node,
                        dry_run,
                    )
                    .await
                    {
                        Ok(count) => {
                            progress.add(deleted_counts(chunk.len(), count));
                            ctx.report(progress, vec![]).await;
                        }
                        Err(error) => {
                            ctx.fail(&error).await;
                            return;
                        }
                    }
                }
            }

            cursor = page.cursor;
            if cursor == "0" {
                break;
            }
        }
    }

    let notice = batch_delete_completed_notice(progress, dry_run);
    ctx.finish(notice, vec![]).await;
}

async fn run_batch_ttl_task(ctx: TaskCtx, run: BatchTtlRun) {
    let BatchTtlRun {
        explicit_keys,
        patterns,
        spec,
        dry_run,
        scan_count,
    } = run;
    let mut progress = BatchTtlProgress::default();

    // 勾选来的显式列表。集群下它跨槽位，没有统一落点 —— 传 `None`，
    // `apply_ttl_batch` 据此退化成逐 key。
    for chunk in explicit_keys.chunks(BATCH_TTL_CHUNK) {
        if ctx.stop_if_cancelled().await {
            return;
        }
        match apply_ttl_for_connection(&ctx.state, &ctx.connection_id, chunk, None, &spec, dry_run)
            .await
        {
            Ok(outcome) => {
                progress.add(outcome);
                ctx.report(progress, vec![]).await;
            }
            Err(error) => {
                ctx.fail(&error).await;
                return;
            }
        }
    }

    for pattern in patterns {
        let mut cursor = "0".to_string();
        loop {
            if ctx.stop_if_cancelled().await {
                return;
            }

            let page = match scan_page_with_nodes_for_connection(
                &ctx.state,
                &ctx.connection_id,
                &cursor,
                Some(&pattern),
                scan_count,
            )
            .await
            {
                Ok(page) => page,
                Err(error) => {
                    ctx.fail(&error).await;
                    return;
                }
            };

            for batch in &page.batches {
                // 集群下这一批全部来自同一个节点，整批 pipeline 打给它是安全的。
                let node = batch
                    .node
                    .as_ref()
                    .map(|(host, port)| (host.as_str(), *port));
                for chunk in batch.keys.chunks(BATCH_TTL_CHUNK) {
                    if ctx.stop_if_cancelled().await {
                        return;
                    }
                    match apply_ttl_for_connection(
                        &ctx.state,
                        &ctx.connection_id,
                        chunk,
                        node,
                        &spec,
                        dry_run,
                    )
                    .await
                    {
                        Ok(outcome) => {
                            progress.add(outcome);
                            ctx.report(progress, vec![]).await;
                        }
                        Err(error) => {
                            ctx.fail(&error).await;
                            return;
                        }
                    }
                }
            }

            cursor = page.cursor;
            if cursor == "0" {
                break;
            }
        }
    }

    let notice = batch_ttl_completed_notice(progress, dry_run);
    ctx.finish(notice, vec![]).await;
}

pub async fn apply_ttl_for_connection<K: AsRef<[u8]>>(
    state: &AppState,
    connection_id: &str,
    keys: &[K],
    node: Option<(&str, u16)>,
    spec: &TtlSpec,
    dry_run: bool,
) -> AppResult<BatchTtlProgress> {
    if dry_run {
        // 试算只量、不碰服务端；扫描那一半照跑 —— 那正是要量的东西。
        return Ok(BatchTtlProgress {
            processed: keys.len() as u64,
            succeeded: 0,
            failed: 0,
        });
    }
    let runtime = require_session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    let result = apply_ttl_batch(&mut executor, keys, node, spec).await;
    capabilities::guard(
        state,
        connection_id,
        &runtime,
        CapabilityId::ExpireConditions,
        result,
    )
}

/// 带条件 flag 时服务端「不认识这个参数」：建连时的能力判断错了，整批都会同样失败。
/// 当成任务失败交给 `capabilities::guard` 降级，而不是记成一串 failed 让用户去猜。
fn unsupported_condition(spec: &TtlSpec, detail: &str) -> bool {
    spec.condition.is_some()
        && capabilities::looks_unsupported(CapabilityId::ExpireConditions, detail)
}

pub async fn apply_ttl_batch<K: AsRef<[u8]>>(
    executor: &mut RedisExecutor,
    keys: &[K],
    node: Option<(&str, u16)>,
    spec: &TtlSpec,
) -> AppResult<BatchTtlProgress> {
    if keys.is_empty() {
        return Ok(BatchTtlProgress::default());
    }

    // 集群下没有落点 = 这批 key 跨槽位（勾选来的显式列表），只能逐 key 串行。
    // 按槽位分组得引入 slot→node 映射表，v0.3 不付这个复杂度 ——
    // 勾选的量级是几十到几千，不是百万。
    if executor.is_cluster() && node.is_none() {
        let mut progress = BatchTtlProgress::default();
        for key in keys {
            let command =
                values::build_ttl_command(spec.mode, key.as_ref(), spec.value, spec.condition)?;
            // 单条被拒（ACL、rename-command）记一次 failed 就好，不炸掉整批 ——
            // 与 pipeline 那条路径的口径一致。连接层的错误会在下一个 chunk
            // 取 runtime 时被 `require_session_runtime` 抓到。
            let outcome = match executor.query_raw(command).await {
                Ok(value) => ttl_reply_outcome(Some(&value)),
                Err(AppError::RedisCommandFailed(detail))
                    if unsupported_condition(spec, &detail) =>
                {
                    return Err(AppError::RedisCommandFailed(detail));
                }
                Err(_) => TtlReplyOutcome::Failed,
            };
            progress.record_ttl_reply(outcome);
        }
        return Ok(progress);
    }

    let mut pipeline = redis::pipe();
    for key in keys {
        pipeline.add_command(values::build_ttl_command(
            spec.mode,
            key.as_ref(),
            spec.value,
            spec.condition,
        )?);
    }
    let target = match node {
        Some((host, port)) => PipelineTarget::Node {
            host: host.to_string(),
            port,
        },
        // 单机下落点被忽略，借第一个 key 只是为了满足类型
        None => PipelineTarget::Key(keys[0].as_ref()),
    };
    let replies = executor.query_pipeline_raw(pipeline, target).await?;

    if let Some(detail) = replies.iter().find_map(|reply| match reply {
        redis::Value::ServerError(error) => Some(error.to_string()),
        _ => None,
    }) {
        if unsupported_condition(spec, &detail) {
            return Err(AppError::RedisCommandFailed(detail));
        }
    }

    let mut progress = BatchTtlProgress::default();
    for index in 0..keys.len() {
        progress.record_ttl_reply(ttl_reply_outcome(replies.get(index)));
    }
    Ok(progress)
}

/// 批量任务（批量删除、批量 TTL、导出）的模式列表：逐个过 `batch_scan_pattern`，空的丢掉。
pub(super) fn batch_patterns(patterns: &[String]) -> Vec<String> {
    patterns
        .iter()
        .filter_map(|pattern| batch_scan_pattern(pattern))
        .collect()
}

/// 批量任务的模式**原样使用**，只做 trim。批量删除、批量 TTL 与导出共用。
///
/// 模式来自 `matchPatternFor`（已经是 `cache:page:*` 的形状）或用户手输。
/// v0.3 之前批量删除有自己的一份，会往尾巴上补一个 `*`：对前者会补成 `**`，
/// 对后者更糟 —— 用户输 `cache:page:home` 想精确删掉一个 key，
/// 实际执行的却是 `cache:page:home*`，`home:v2` 与 `homepage` 一起没了。
/// **界面上写的模式必须就是真正执行的模式**，对不可撤销的操作尤其如此。
///
/// 空模式丢掉：空字符串会被 SCAN 当成"不带 MATCH"，那等于对全库动手 ——
/// 不该由一个没填的输入框触发。
fn batch_scan_pattern(pattern: &str) -> Option<String> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        None
    } else {
        Some(pattern.to_string())
    }
}

/// 试算注册成单独的任务类型。
///
/// 不分的话，点「试算」时状态栏会显示「批量删除 正在运行」—— 那一秒用户
/// 会以为自己点错按钮把库删了。前端的 `TASK_TYPE_LABEL` 给这两个后缀
/// 配了「（试算）」的文案。
fn batch_task_type(base: &str, dry_run: bool) -> String {
    if dry_run {
        format!("{base}_dry_run")
    } else {
        base.to_string()
    }
}

/// 一条 TTL 回复的结局。见 `TtlReplyOutcome` 的文档注释。
///
/// `optional_value` 已经把 `ServerError`（pipeline 开了 `ignore_errors`，
/// 被 ACL 或 `rename-command` 拒掉的那一格就是它）、`Nil`、以及认不出的形状
/// 统一成 `None`，所以这里不必再分一次。
fn ttl_reply_outcome(value: Option<&redis::Value>) -> TtlReplyOutcome {
    match redis_values::optional_value::<i64>(value) {
        Some(1) => TtlReplyOutcome::Changed,
        Some(_) => TtlReplyOutcome::Unchanged,
        // 缺格子也走这里 —— 宁可多报一个失败，也不要把没设上的算成设上了
        None => TtlReplyOutcome::Failed,
    }
}

/// 批量 TTL 的参数校验。
///
/// 三条拒绝里有两条是"等于立即删除"的形状。前端已经拦了，**后端必须再拦一次** ——
/// 前端拦不住的路径（以后的脚本入口、被改坏的前端）会变成一次静默的百万级删除。
/// 见 `doc/backend/tasks.md`「批量 TTL 的后端校验」。
///
/// `now_unix` 由调用方传入，测试才不必依赖真实时钟。
fn validate_ttl_spec(spec: &TtlSpec, now_unix: i64) -> AppResult<()> {
    match spec.mode {
        TtlMode::Persist => {
            if spec.condition.is_some() {
                return Err(AppError::TaskInvalidRequest(
                    "PERSIST does not take a condition".into(),
                ));
            }
        }
        TtlMode::Relative => {
            // `EXPIRE key 0` 立刻删掉 key
            if require_ttl_value(spec)? <= 0 {
                return Err(AppError::coded(ErrorCode::TtlRelativeTooShort).into());
            }
        }
        TtlMode::Absolute => {
            // `EXPIREAT` 一个过去的时间戳同样是立刻删除
            if require_ttl_value(spec)? <= now_unix {
                return Err(AppError::coded(ErrorCode::TtlAbsoluteInPast).into());
            }
        }
    }
    Ok(())
}

fn require_ttl_value(spec: &TtlSpec) -> AppResult<i64> {
    spec.value
        .ok_or_else(|| AppError::TaskInvalidRequest("A TTL value is required for this mode".into()))
}

pub(crate) fn current_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// 批量删除完成时的摘要。
///
/// 真跑时不带：计数已经说明一切，`succeeded` 就是 `DEL` 真的删掉的个数。
/// `processed - succeeded` 是「扫到时还在、删的时候已经不在了」（自然过期
/// 或别人先删了），不必单列 —— 界面上不显示 `processed`，
/// 也就不会有批量 TTL 那种"成功 87 是不是漏了 13"的困惑（`doc/backend/tasks.md`「进度口径」）。
///
/// 试算反过来：命中数是它唯一的产物，必须说出来。
fn batch_delete_completed_notice(progress: TaskCounts, dry_run: bool) -> Option<TaskNotice> {
    dry_run.then_some(TaskNotice::Matched {
        keys: progress.processed,
    })
}

/// 完成时的摘要。
///
/// **「未变更」必须说出来**：勾了 100 个看到"成功 87"会让人以为漏了 13 个，
/// 然后去翻日志找一个不存在的 bug。见 `doc/backend/tasks.md`「进度口径」。
fn batch_ttl_completed_notice(progress: BatchTtlProgress, dry_run: bool) -> Option<TaskNotice> {
    if dry_run {
        return Some(TaskNotice::Matched {
            keys: progress.processed,
        });
    }

    let unchanged = progress.skipped();
    (unchanged > 0 || progress.failed > 0).then_some(TaskNotice::TtlApplied {
        succeeded: progress.succeeded,
        unchanged,
        failed: progress.failed,
    })
}

/// 删掉一个 chunk，连接从会话里取。批量删除任务的每一批都走这里。
///
/// 与下面的 `delete_key_chunk` 一样是 `pub` 的 —— e2e 直接驱动真正接触服务端的这一层
/// （`apply_ttl_for_connection` / `scan_one_page` 是同样的先例）。
/// 「真实服务端到底怎么匹配、试算是不是真的没碰它」只有在那里才测得到，
/// 见 `tests/redis_phase5b.rs`。
pub async fn delete_chunk_for_connection<K: AsRef<[u8]>>(
    state: &AppState,
    connection_id: &str,
    chunk: &[K],
    node: Option<(&str, u16)>,
    dry_run: bool,
) -> AppResult<u64> {
    if dry_run {
        // 试算只量、不碰服务端；扫描那一半照跑 —— 那正是要量的东西。
        // 计数在调用方：`processed` 加 chunk 长度，`succeeded` 加这里返回的 0。
        // 与 `apply_ttl_for_connection` 同一口径，前端两个对话框都读 processed。
        return Ok(0);
    }
    let runtime = require_session_runtime(state, connection_id).await?;
    let mut executor = runtime.executor.lock().await;
    delete_key_chunk(&mut executor, chunk, node).await
}

/// `DEL` 一个 chunk。三种形状，取决于集群与落点。
///
/// - **单机**：一条 `DEL k1 k2 … k5000`，一次往返。这是最优形状。
/// - **集群 + 有落点**（分节点扫回来的一批）：pipeline 一批**单 key** `DEL`
///   打给该节点，一次往返。
/// - **集群 + 没落点**（用户勾选来的显式列表跨槽位）：逐 key 串行。
///   按槽位分组得引入 slot→node 映射表，这个复杂度暂时不付 ——
///   勾选的量级是几十到几千，不是百万。见 `doc/backend/cluster.md`「批量写：按节点整批或逐 key」。
///
/// **集群下即使同一个节点也不能发多 key `DEL`。** 多 key 命令要求**同槽位**，
/// 不只是同节点：一个主节点持有五千多个槽位，一页扫回来的 key 必然散在其中
/// 好几个上，一条 `DEL k1 k2 …` 会被服务端拒成 `CROSSSLOT Keys in request
/// don't hash to the same slot`。所以按节点分组之后仍然是「pipeline of 单 key
/// `DEL`」，**不要**把它"优化"成一条多 key `DEL` —— 单机测试会全绿，集群上炸。
///
/// 和 `delete_chunk_for_connection` 一样是 `pub` 的，理由见那里 —— 拿到
/// executor 就能在 e2e 里直接驱动，不必经过会话与任务。
pub async fn delete_key_chunk<K: AsRef<[u8]>>(
    executor: &mut RedisExecutor,
    keys: &[K],
    node: Option<(&str, u16)>,
) -> AppResult<u64> {
    if keys.is_empty() {
        return Ok(0);
    }

    if !executor.is_cluster() {
        let mut command = redis::cmd("DEL");
        for key in keys {
            command.arg(key.as_ref());
        }
        return del_reply_count(executor.query_raw(command).await?);
    }

    let Some((host, port)) = node else {
        let mut deleted = 0_u64;
        for key in keys {
            let mut command = redis::cmd("DEL");
            command.arg(key.as_ref());
            deleted += del_reply_count(executor.query_raw(command).await?)?;
        }
        return Ok(deleted);
    };

    let mut pipeline = redis::pipe();
    for key in keys {
        let mut command = redis::cmd("DEL");
        command.arg(key.as_ref());
        pipeline.add_command(command);
    }
    let replies = executor
        .query_pipeline_raw(
            pipeline,
            PipelineTarget::Node {
                host: host.to_string(),
                port,
            },
        )
        .await?;

    let mut deleted = 0_u64;
    for index in 0..keys.len() {
        // pipeline 开着 `ignore_errors`：被 ACL 或 `rename-command` 拒掉的是
        // `Value::ServerError` 那一格，而不是整批失败。失败语义与逐 key 那条路
        // 保持一致 —— 只要有一格读不出整数就整批返回 `Err`，让调用方走
        // `TaskCtx::fail` 把任务判失败并中止。
        let count: u64 = redis_values::optional_value::<i64>(replies.get(index))
            .map(|count| count.max(0) as u64)
            .ok_or_else(|| AppError::RedisCommandFailed("DEL failed".to_string()))?;
        deleted += count;
    }
    Ok(deleted)
}

fn del_reply_count(value: redis::Value) -> AppResult<u64> {
    let count: i64 = redis::FromRedisValue::from_redis_value(value)
        .map_err(|e| AppError::RedisCommandFailed(e.to_string()))?;
    Ok(count.max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::{
        batch_delete_chunk_size, batch_delete_completed_notice, batch_scan_pattern,
        batch_task_type, batch_ttl_completed_notice, ttl_reply_outcome, validate_ttl_spec,
        TtlReplyOutcome, TtlSpec,
    };
    use crate::error::{AppError, ErrorCode};
    use crate::models::{TaskNotice, TaskStatus, TtlCondition, TtlMode};
    use crate::services::task::context::{BatchTtlProgress, TaskCounts};
    use crate::services::task::registry::{
        mark_task_completed_with_notice, mark_task_failed, register_task,
    };
    use crate::services::task::test_support::failed_code;
    use crate::state::AppState;

    /* ── 批量 TTL ─────────────────────────────────────── */

    fn relative_spec(seconds: i64) -> TtlSpec {
        TtlSpec {
            mode: TtlMode::Relative,
            value: Some(seconds),
            condition: None,
        }
    }

    #[test]
    fn ttl_reply_one_is_changed_zero_is_unchanged_and_error_is_failed() {
        // 0 既不是成功也不是失败：key 不存在、条件不满足、或 PERSIST 时本来就没 TTL。
        // 把它算进任何一边，界面上的数字就对不上了。
        assert_eq!(
            ttl_reply_outcome(Some(&redis::Value::Int(1))),
            TtlReplyOutcome::Changed
        );
        assert_eq!(
            ttl_reply_outcome(Some(&redis::Value::Int(0))),
            TtlReplyOutcome::Unchanged
        );
        // pipeline 回来的格子比 key 少：当失败，不要静默当成设上了
        assert_eq!(ttl_reply_outcome(None), TtlReplyOutcome::Failed);
        assert_eq!(
            ttl_reply_outcome(Some(&redis::Value::Nil)),
            TtlReplyOutcome::Failed
        );
        // 认不出的形状同样当失败
        assert_eq!(
            ttl_reply_outcome(Some(&redis::Value::Okay)),
            TtlReplyOutcome::Failed
        );
        // 被 ACL 拒掉的那一格是 `Value::ServerError`，它的内部表示是
        // crate 私有的、单元测试里构造不出来 —— 走的是与上面同一条
        // `optional_value → None` 的路。真实服务端的形状由 e2e 覆盖。
    }

    #[test]
    fn batch_ttl_progress_counts_unchanged_as_neither_success_nor_failure() {
        let mut progress = BatchTtlProgress::default();
        progress.record_ttl_reply(TtlReplyOutcome::Changed);
        progress.record_ttl_reply(TtlReplyOutcome::Changed);
        progress.record_ttl_reply(TtlReplyOutcome::Unchanged);
        progress.record_ttl_reply(TtlReplyOutcome::Failed);

        assert_eq!(progress.processed, 4);
        assert_eq!(progress.succeeded, 2);
        assert_eq!(progress.failed, 1);
        // 未变更由前端从这三个数算出来，见 doc/backend/tasks.md「进度口径」
        assert_eq!(progress.processed - progress.succeeded - progress.failed, 1);
    }

    #[test]
    fn batch_ttl_progress_adds_batches() {
        let mut total = BatchTtlProgress {
            processed: 3,
            succeeded: 2,
            failed: 1,
        };
        total.add(BatchTtlProgress {
            processed: 2,
            succeeded: 1,
            failed: 0,
        });

        assert_eq!(total.processed, 5);
        assert_eq!(total.succeeded, 3);
        assert_eq!(total.failed, 1);
    }

    #[test]
    fn validate_ttl_spec_rejects_the_shapes_that_mean_delete_now() {
        // EXPIRE key 0 立刻删掉 key
        assert_eq!(
            validate_ttl_spec(&relative_spec(0), 1_700_000_000)
                .unwrap_err()
                .code(),
            ErrorCode::TtlRelativeTooShort
        );
        assert!(validate_ttl_spec(&relative_spec(-5), 1_700_000_000).is_err());
        assert!(validate_ttl_spec(&relative_spec(1), 1_700_000_000).is_ok());

        // EXPIREAT 一个过去的时间戳同样是立刻删除
        let past = TtlSpec {
            mode: TtlMode::Absolute,
            value: Some(1_699_999_999),
            condition: None,
        };
        assert_eq!(
            validate_ttl_spec(&past, 1_700_000_000).unwrap_err().code(),
            ErrorCode::TtlAbsoluteInPast
        );

        let now_exactly = TtlSpec {
            value: Some(1_700_000_000),
            ..past
        };
        assert!(validate_ttl_spec(&now_exactly, 1_700_000_000).is_err());
        let future = TtlSpec {
            value: Some(1_700_000_001),
            ..past
        };
        assert!(validate_ttl_spec(&future, 1_700_000_000).is_ok());
    }

    #[test]
    fn validate_ttl_spec_requires_a_value_unless_persisting() {
        let missing = TtlSpec {
            mode: TtlMode::Relative,
            value: None,
            condition: None,
        };
        assert!(validate_ttl_spec(&missing, 1_700_000_000).is_err());

        let persist = TtlSpec {
            mode: TtlMode::Persist,
            value: None,
            condition: None,
        };
        assert!(validate_ttl_spec(&persist, 1_700_000_000).is_ok());
    }

    #[test]
    fn validate_ttl_spec_rejects_a_condition_on_persist() {
        // PERSIST 没有条件 flag。界面上选「不过期」时条件区整块禁用，
        // 这里是同一条规则的后端一侧。
        let persist_with_condition = TtlSpec {
            mode: TtlMode::Persist,
            value: None,
            condition: Some(TtlCondition::Nx),
        };
        assert_eq!(
            validate_ttl_spec(&persist_with_condition, 1_700_000_000)
                .unwrap_err()
                .payload()
                .detail
                .as_deref(),
            Some("PERSIST does not take a condition")
        );
    }

    #[test]
    fn batch_pattern_is_used_verbatim_and_empty_is_dropped() {
        // 模式来自 matchPatternFor（已经是 `cache:page:*` 的形状），补就成了 `**`
        assert_eq!(
            batch_scan_pattern("  cache:page:*  "),
            Some("cache:page:*".to_string())
        );
        // 不补星号这条对删除更要紧：想精确删掉 `cache:page:home` 一个 key 的人，
        // 补完变成 `home*`，`home:v2` 与 `homepage` 会一起没。
        assert_eq!(
            batch_scan_pattern("cache:page:home"),
            Some("cache:page:home".to_string())
        );
        // 空模式会被 SCAN 当成"不带 MATCH" = 对全库动手。
        // 不该由一个没填的输入框触发。
        assert_eq!(batch_scan_pattern("   "), None);
        assert_eq!(batch_scan_pattern(""), None);
    }

    #[test]
    fn dry_run_registers_a_task_type_of_its_own() {
        // 状态栏显示「批量删除 正在运行」而实际只在数数，会让人以为自己删了库
        assert_eq!(
            batch_task_type("batch_delete", true),
            "batch_delete_dry_run"
        );
        assert_eq!(batch_task_type("batch_delete", false), "batch_delete");
        assert_eq!(batch_task_type("batch_ttl", true), "batch_ttl_dry_run");
        assert_eq!(batch_task_type("batch_ttl", false), "batch_ttl");
    }

    #[test]
    fn batch_delete_completed_notice_only_speaks_for_the_dry_run() {
        let progress = TaskCounts {
            processed: 12_431,
            succeeded: 0,
            failed: 0,
        };
        assert_eq!(
            batch_delete_completed_notice(progress, true),
            Some(TaskNotice::Matched { keys: 12_431 })
        );

        // 真跑靠计数说话，不必再来一句
        assert_eq!(
            batch_delete_completed_notice(
                TaskCounts {
                    processed: 12_431,
                    succeeded: 12_400,
                    failed: 0,
                },
                false
            ),
            None
        );
    }

    #[test]
    fn batch_ttl_completed_notice_spells_out_unchanged_keys() {
        let clean = BatchTtlProgress {
            processed: 10,
            succeeded: 10,
            failed: 0,
        };
        assert_eq!(batch_ttl_completed_notice(clean, false), None);

        let mixed = BatchTtlProgress {
            processed: 100,
            succeeded: 87,
            failed: 2,
        };
        let notice = batch_ttl_completed_notice(mixed, false).unwrap();
        assert_eq!(
            notice,
            TaskNotice::TtlApplied {
                succeeded: 87,
                unchanged: 11,
                failed: 2,
            }
        );
        assert_eq!(notice.fallback(), "Set 87 keys, 11 unchanged, 2 failed");

        let only_unchanged = BatchTtlProgress {
            processed: 5,
            succeeded: 3,
            failed: 0,
        };
        assert_eq!(
            batch_ttl_completed_notice(only_unchanged, false).map(|notice| notice.fallback()),
            Some("Set 3 keys, 2 unchanged".into())
        );

        // 试算只报命中数 —— 它一个 key 都没改
        assert_eq!(
            batch_ttl_completed_notice(
                BatchTtlProgress {
                    processed: 12_431,
                    succeeded: 0,
                    failed: 0,
                },
                true
            ),
            Some(TaskNotice::Matched { keys: 12_431 })
        );
    }

    #[tokio::test]
    async fn batch_ttl_completion_carries_the_summary_but_never_revives_a_failed_task() {
        let state = AppState::default();
        let started =
            register_task(&state, "conn-1".into(), "local".into(), "batch_ttl".into()).await;

        let summary = TaskNotice::TtlApplied {
            succeeded: 3,
            unchanged: 1,
            failed: 0,
        };
        let snapshot =
            mark_task_completed_with_notice(&state, &started.task_id, Some(summary.clone()))
                .await
                .unwrap();
        assert_eq!(snapshot.status, TaskStatus::Completed);
        assert_eq!(snapshot.notice, Some(summary.clone()));
        assert_eq!(snapshot.message.as_deref(), Some("Set 3 keys, 1 unchanged"));

        let failed =
            register_task(&state, "conn-1".into(), "local".into(), "batch_ttl".into()).await;
        mark_task_failed(
            &state,
            &failed.task_id,
            &AppError::TaskFailed("boom".into()),
        )
        .await
        .unwrap();
        let snapshot = mark_task_completed_with_notice(&state, &failed.task_id, Some(summary))
            .await
            .unwrap();
        assert_eq!(snapshot.status, TaskStatus::Failed);
        assert_eq!(failed_code(&snapshot), Some("redis.task_failed"));
    }

    /// 有落点那条路发的是 5000 条独立的单 key `DEL`（同节点也不能合成一条，
    /// 跨槽位会被拒），请求体积与解析开销高一个量级，所以块要更小。
    #[test]
    fn splits_node_routed_delete_batches_into_smaller_chunks() {
        assert!(batch_delete_chunk_size(true) < batch_delete_chunk_size(false));
    }
}

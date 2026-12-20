use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{
    BatchDeleteTaskOptions, BatchTtlTaskOptions, CommandLogEvent, CommandResult, ConnectionConfig,
    ConnectionOpened, ConnectionStatusEvent, ExportKeysTaskOptions, ImportKeysTaskOptions,
    KeyListResult, KeyMeta, KeyScanTaskOptions, MemoryAnalysisTaskOptions, RedisText,
    SubscriptionTaskOptions, TaskStarted, TaskStatusSnapshot, TransientSecrets, TtlCondition,
    TtlMode,
};
use crate::services::credential_store::{connection_store_error, KeyringCredentialStore};
use crate::services::redis_values::{decode_key, decode_keys};
use crate::services::task::TaskEventSink;
use crate::services::{json, values};
use crate::state::AppState;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager, State};

/// 任务事件发往 `redis://task-progress`。服务层只认 `TaskEventSink`，`AppHandle` 止于命令层。
fn task_event_sink(app: AppHandle) -> TaskEventSink {
    Arc::new(move |event| {
        let _ = app.emit("redis://task-progress", event);
    })
}

#[tauri::command]
pub async fn redis_start_clone_key(
    app: AppHandle,
    state: State<'_, AppState>,
    source_connection_id: String,
    target_connection_id: String,
    source_key_base64: String,
    target_key_base64: String,
    expiry: values::KeyExpiry,
) -> AppResult<TaskStarted> {
    let source_key = decode_key(&source_key_base64)?;
    let target_key = decode_key(&target_key_base64)?;
    values::start_clone_task(
        Some(task_event_sink(app)),
        state.inner(),
        &source_connection_id,
        &target_connection_id,
        &source_key,
        &target_key,
        expiry,
    )
    .await
}

#[tauri::command]
pub async fn redis_get_clone_task(
    state: State<'_, AppState>,
    task_id: String,
) -> AppResult<crate::models::CloneTaskSnapshot> {
    values::get_clone_task(state.inner(), &task_id).await
}

#[tauri::command]
pub async fn redis_key_exists(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
) -> AppResult<bool> {
    let key = decode_key(&key_base64)?;
    values::key_exists(state.inner(), &connection_id, &key).await
}

#[tauri::command]
pub async fn redis_create_key(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    value: values::CreateKeyValue,
    expiry: values::KeyExpiry,
) -> AppResult<values::KeyWriteResult> {
    let key = decode_key(&key_base64)?;
    values::create_key(state.inner(), &connection_id, &key, value, expiry).await
}

#[tauri::command]
pub async fn redis_open_connection(
    state: State<'_, AppState>,
    config: ConnectionConfig,
) -> AppResult<ConnectionOpened> {
    crate::services::connection::open_connection(state.inner(), config).await
}

#[tauri::command]
pub async fn redis_open_stored_connection(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_key: String,
    db: Option<i64>,
    transient_secrets: Option<TransientSecrets>,
) -> AppResult<ConnectionOpened> {
    let path = connections_path(&app)?;
    let secrets = KeyringCredentialStore;
    let transient_version = state.transient_secrets_version(&connection_key);
    let effective_transient =
        effective_transient_secrets(state.inner(), &connection_key, transient_secrets.as_ref());
    let config = crate::services::connection_store::resolve_connection_config(
        path,
        &secrets,
        &connection_key,
        db,
        effective_transient.as_ref(),
    )?;
    // 静态配置校验（如降级保存的 SSH 连接缺少密码与私钥时的 `config.ssh_auth_required`）放在
    // `connecting` / `failed` 事件之前，避免前端在弹临时凭据框的同时收到一条常驻红色失败 toast。
    crate::services::config::build_connection_plan(&config)?;
    let connection_name = connection_name_for_config(&config);

    emit_connection_status(
        &app,
        connection_status_event(
            None,
            Some(&connection_key),
            &connection_name,
            "connecting",
            None,
        ),
    );

    let result = crate::services::connection::open_connection(state.inner(), config).await;
    match result {
        Ok(opened) => {
            if let Some(incoming) = transient_secrets.as_ref() {
                state.merge_transient_secrets_if_unchanged(
                    &connection_key,
                    transient_version,
                    incoming,
                );
            }
            emit_connection_status(
                &app,
                connection_status_event(
                    Some(&opened.connection_id),
                    Some(&connection_key),
                    &opened.connection_name,
                    "ready",
                    None,
                ),
            );
            Ok(opened)
        }
        Err(err) => {
            emit_connection_status(
                &app,
                connection_status_event(
                    None,
                    Some(&connection_key),
                    &connection_name,
                    "failed",
                    Some(&err),
                ),
            );
            Err(err)
        }
    }
}

fn effective_transient_secrets(
    state: &AppState,
    connection_key: &str,
    incoming: Option<&TransientSecrets>,
) -> Option<TransientSecrets> {
    let mut merged = state
        .transient_secrets_for(connection_key)
        .unwrap_or_default();
    if let Some(incoming) = incoming {
        merged.merge_from(incoming);
    }
    (!merged.is_empty()).then_some(merged)
}

#[tauri::command]
pub async fn redis_close_connection(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
) -> AppResult<()> {
    let connection_name = state
        .sessions
        .lock()
        .await
        .get(&connection_id)
        .map(|session| session.connection_name.clone())
        .unwrap_or_else(|| connection_id.clone());

    crate::services::connection::close_connection(state.inner(), &connection_id).await?;
    emit_connection_status(
        &app,
        connection_status_event(Some(&connection_id), None, &connection_name, "closed", None),
    );
    Ok(())
}

#[tauri::command]
pub async fn redis_execute_cli(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    command_line: String,
) -> AppResult<CommandResult> {
    let started = Instant::now();
    let (command, args) = summarize_cli_for_log(&command_line);
    let result =
        crate::services::connection::execute_cli(state.inner(), &connection_id, &command_line)
            .await;
    emit_command_log(
        &app,
        state.inner(),
        &connection_id,
        command,
        args,
        result
            .as_ref()
            .map(|result| result.elapsed_ms)
            .unwrap_or_else(|_| started.elapsed().as_millis()),
        if result.is_ok() { "success" } else { "error" },
    )
    .await;
    result
}

#[tauri::command]
/// 返回的每个 key 都带类型。`with_ttl` 会额外补一批 `TTL` —— 每 key 多一条命令，
/// 成本翻倍，所以由调用方按设置项决定要不要，默认不取。
pub async fn redis_scan_keys(
    state: State<'_, AppState>,
    connection_id: String,
    cursor: String,
    pattern: Option<String>,
    count: Option<usize>,
    with_ttl: Option<bool>,
) -> AppResult<KeyListResult> {
    crate::services::connection::scan_keys(
        state.inner(),
        &connection_id,
        &cursor,
        pattern,
        count,
        with_ttl.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn redis_get_key_meta(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
) -> AppResult<KeyMeta> {
    let key = decode_key(&key_base64)?;
    crate::services::connection::get_key_meta(state.inner(), &connection_id, &key).await
}

/* ── 按类型划分的取值命令 ─────────────────────────────
参数形状按每种类型真实的分页语义设计，不做统一抽象。
见 doc/backend/ipc-contract.md「参数形状按分页语义」。 */

#[tauri::command]
pub async fn redis_get_string_value(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
) -> AppResult<RedisText> {
    let key = decode_key(&key_base64)?;
    values::get_string_value(state.inner(), &connection_id, &key).await
}

#[tauri::command]
pub async fn redis_get_hash_entries(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    cursor: String,
    pattern: Option<String>,
    count: Option<usize>,
) -> AppResult<values::HashPage> {
    let key = decode_key(&key_base64)?;
    values::get_hash_entries(state.inner(), &connection_id, &key, &cursor, pattern, count).await
}

#[tauri::command]
pub async fn redis_get_set_members(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    cursor: String,
    pattern: Option<String>,
    count: Option<usize>,
) -> AppResult<values::MemberPage> {
    let key = decode_key(&key_base64)?;
    values::get_set_members(state.inner(), &connection_id, &key, &cursor, pattern, count).await
}

#[tauri::command]
pub async fn redis_get_list_range(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    start: i64,
    stop: i64,
) -> AppResult<values::ListPage> {
    let key = decode_key(&key_base64)?;
    values::get_list_range(state.inner(), &connection_id, &key, start, stop).await
}

#[tauri::command]
pub async fn redis_get_zset_range(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    start: i64,
    stop: i64,
    rev: Option<bool>,
) -> AppResult<values::ZSetPage> {
    let key = decode_key(&key_base64)?;
    values::get_zset_range(
        state.inner(),
        &connection_id,
        &key,
        start,
        stop,
        rev.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn redis_get_stream_entries(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    start: String,
    end: String,
    count: Option<usize>,
    rev: Option<bool>,
) -> AppResult<values::StreamPage> {
    let key = decode_key(&key_base64)?;
    values::get_stream_entries(
        state.inner(),
        &connection_id,
        &key,
        &start,
        &end,
        count,
        rev.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn redis_get_stream_groups(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
) -> AppResult<Vec<values::StreamGroup>> {
    let key = decode_key(&key_base64)?;
    values::get_stream_groups(state.inner(), &connection_id, &key).await
}

/// `XINFO CONSUMERS`。组名是原始字节的 base64，与 `StreamGroup.name` 往返。
#[tauri::command]
pub async fn redis_get_stream_consumers(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
) -> AppResult<Vec<values::StreamConsumer>> {
    let key = decode_key(&key_base64)?;
    values::get_stream_consumers(state.inner(), &connection_id, &key, &group_base64).await
}

/// `XPENDING key group` 的汇总：条数、ID 范围、每个消费者持有多少。
#[tauri::command]
pub async fn redis_get_stream_pending_summary(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
) -> AppResult<values::StreamPendingSummary> {
    let key = decode_key(&key_base64)?;
    values::get_stream_pending_summary(state.inner(), &connection_id, &key, &group_base64).await
}

/// PEL 明细，ID 区间分页（与条目分页同一个开区间语义）。最小闲置由后端分批读出后筛，
/// 一次调用的扫描量有上限，续页从返回的 `next` 接着读。
#[tauri::command]
pub async fn redis_get_stream_pending(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
    query: values::StreamPendingQuery,
) -> AppResult<values::StreamPendingPage> {
    let key = decode_key(&key_base64)?;
    values::get_stream_pending(state.inner(), &connection_id, &key, &group_base64, &query).await
}

/// HLL 的估算基数（PFCOUNT）。对非 HLL 值原样透传服务端的 WRONGTYPE ——
/// 前端靠这个错误进入"只读原始字节"的回退态。
#[tauri::command]
pub async fn redis_get_hll_count(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::get_hll_count(state.inner(), &connection_id, &key).await
}

/// HLL 结构查看器的数据：头部字段 + 展开成 16,384 个值的寄存器数组。
#[tauri::command]
pub async fn redis_inspect_hll(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
) -> AppResult<crate::services::hll::HllInspect> {
    let key = decode_key(&key_base64)?;
    values::inspect_hll(state.inner(), &connection_id, &key).await
}

/// 位图模式的一个窗口：`STRLEN` + `GETRANGE`，`length` 上限 64 KiB。
/// 窗口是有意的局部，不是截断 —— `data` 不带 `totalBytes`，总长在 `strlen`。
#[tauri::command]
pub async fn redis_get_string_range(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    offset: u64,
    length: u64,
) -> AppResult<values::StringRange> {
    let key = decode_key(&key_base64)?;
    values::get_string_range(state.inner(), &connection_id, &key, offset, length).await
}

/// 从 `start_byte` 起找下一个值为 `bit` 的位，1 MiB 一块、每次最多扫 16 MiB。
#[tauri::command]
pub async fn redis_bitpos(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    bit: u8,
    start_byte: u64,
) -> AppResult<values::BitposResult> {
    let key = decode_key(&key_base64)?;
    values::bitpos(state.inner(), &connection_id, &key, bit, start_byte).await
}

/// 不超过 1 MiB 的值的全量 `BITCOUNT`。更大的值报错，走任务 `redis_start_bitcount`。
#[tauri::command]
pub async fn redis_bitcount(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::bitcount(state.inner(), &connection_id, &key).await
}

/// 按定位符重取一个完整的值，上限 8 MB。
///
/// 集合成员与 Hash 字段在分页里是按 64 KiB 截断的（`MEMBER_VALUE_LIMIT`），
/// 而半截 gzip 跟半截 msgpack 一样解不开 —— 想解码就得先有完整字节。
///
/// **必须由用户显式触发**，不是把分页的上限放大：一页 200 条各 8 MB
/// 是 1.6 GB。见 `doc/backend/ipc-contract.md`「完整值重取」。
#[tauri::command]
pub async fn redis_get_full_value(
    state: State<'_, AppState>,
    connection_id: String,
    target: values::ValueRef,
) -> AppResult<RedisText> {
    values::get_full_value(state.inner(), &connection_id, &target).await
}

/* ── JSON ─────────────────────────────────────────────
定位符是路径段数组，JSONPath 只在 `services/json.rs` 拼。读路径不用 MULTI、不用脚本：
只读 ACL 用户两样都没有。见 doc/backend/json.md。 */

/// 单个节点（`path` 为空是根）。
#[tauri::command]
pub async fn redis_json_node(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
) -> AppResult<json::JsonEntry> {
    let key = decode_key(&key_base64)?;
    json::get_node(state.inner(), &connection_id, &key, &path).await
}

/// 对象的字段名单。超过默认门槛回 `tooWide`、不发 `OBJKEYS`；`force` 是「仍然列出」。
#[tauri::command]
pub async fn redis_json_object_keys(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
    force: bool,
) -> AppResult<json::JsonObjectKeys> {
    let key = decode_key(&key_base64)?;
    json::get_object_keys(state.inner(), &connection_id, &key, &path, force).await
}

/// 对象里一窗字段的明细，按名字取，与 `names_base64` 一一对齐。
#[tauri::command]
pub async fn redis_json_object_window(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
    names_base64: Vec<String>,
) -> AppResult<Vec<json::JsonEntry>> {
    let key = decode_key(&key_base64)?;
    json::get_object_window(state.inner(), &connection_id, &key, &path, &names_base64).await
}

/// 数组从 `start` 起 `count` 项的明细。
#[tauri::command]
pub async fn redis_json_array_window(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
    start: u64,
    count: u64,
) -> AppResult<json::JsonArrayWindow> {
    let key = decode_key(&key_base64)?;
    json::get_array_window(state.inner(), &connection_id, &key, &path, start, count).await
}

/// 节点「以文本打开 / 编辑」的预检。
#[tauri::command]
pub async fn redis_json_text_budget(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
) -> AppResult<crate::models::JsonTextBudget> {
    let key = decode_key(&key_base64)?;
    json::get_text_budget(state.inner(), &connection_id, &key, &path).await
}

/// 节点的 JSON 原文，不截断：超过上限报 `redis.json_text_too_large`。
#[tauri::command]
pub async fn redis_json_get_text(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
) -> AppResult<RedisText> {
    let key = decode_key(&key_base64)?;
    json::get_text(state.inner(), &connection_id, &key, &path).await
}

/// 写一个节点。`path` 为空是整份写回根路径（脚本，保留 TTL）；其余是 `JSON.SET … XX`。
#[tauri::command]
pub async fn redis_json_set(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
    input: json::JsonInput,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    json::set_value(state.inner(), &connection_id, &key, &path, &input).await
}

/// 在对象 `path` 下新增字段：`JSON.SET … NX`，名字已被占用报 `redis.json_path_exists`，不覆盖。
#[tauri::command]
pub async fn redis_json_add_field(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
    name_base64: String,
    input: json::JsonInput,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    json::add_field(
        state.inner(),
        &connection_id,
        &key,
        &path,
        &name_base64,
        &input,
    )
    .await
}

/// 在数组 `path` 的下标 `index` 前插入；`index` 为 null 是追加到末尾。下标要是非负整数。
#[tauri::command]
pub async fn redis_json_array_insert(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
    index: Option<serde_json::Number>,
    input: json::JsonInput,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    let index = index.as_ref().map(json::array_index).transpose()?;
    json::insert_array_item(state.inner(), &connection_id, &key, &path, index, &input).await
}

/// 删除一个节点。不能删根：删根就是删 key，走 `redis_delete_keys`。
#[tauri::command]
pub async fn redis_json_delete(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    path: Vec<json::JsonSegment>,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    json::delete_node(state.inner(), &connection_id, &key, &path).await
}

/// 用户手输的 JSONPath 查询，原样发 `JSON.GET key <jsonPath>`；结果是服务端原文，超过上限截断。只读。
#[tauri::command]
pub async fn redis_json_query(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    json_path: String,
) -> AppResult<RedisText> {
    let key = decode_key(&key_base64)?;
    json::query(state.inner(), &connection_id, &key, &json_path).await
}

/// 面包屑与「复制路径」的路径文本。不连服务端。
#[tauri::command]
pub fn redis_json_display_path(path: Vec<json::JsonSegment>) -> AppResult<String> {
    json::display_path(&path)
}

/* ── 写入命令 ─────────────────────────────────────────
只读性由这些命令自身保证：每一条在服务层入口显式判 session.readonly，
不经过 readonly.rs 的命令名匹配。见 doc/backend/sessions.md「只读属于会话」。 */

#[tauri::command]
pub async fn redis_set_string_value(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    value_base64: String,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    values::set_string_value(state.inner(), &connection_id, &key, &value_base64).await
}

#[tauri::command]
pub async fn redis_set_hash_field(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    field_base64: String,
    value_base64: String,
    ttl: Option<values::HashFieldInitialTtl>,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    values::set_hash_field(
        state.inner(),
        &connection_id,
        &key,
        &field_base64,
        &value_base64,
        ttl,
    )
    .await
}

#[tauri::command]
pub async fn redis_set_hash_field_ttl(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    fields_base64: Vec<String>,
    mode: TtlMode,
    value: Option<i64>,
    condition: Option<TtlCondition>,
) -> AppResult<Vec<values::HashFieldTtlOutcome>> {
    let key = decode_key(&key_base64)?;
    values::set_hash_field_ttl(
        state.inner(),
        &connection_id,
        &key,
        &fields_base64,
        mode,
        value,
        condition,
    )
    .await
}

#[tauri::command]
pub async fn redis_rename_hash_field(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    old_field_base64: String,
    new_field_base64: String,
    value_base64: String,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    values::rename_hash_field(
        state.inner(),
        &connection_id,
        &key,
        &old_field_base64,
        &new_field_base64,
        &value_base64,
    )
    .await
}

#[tauri::command]
pub async fn redis_delete_hash_fields(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    fields_base64: Vec<String>,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::delete_hash_fields(state.inner(), &connection_id, &key, &fields_base64).await
}

#[tauri::command]
pub async fn redis_add_set_members(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    members_base64: Vec<String>,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::add_set_members(state.inner(), &connection_id, &key, &members_base64).await
}

#[tauri::command]
pub async fn redis_delete_set_members(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    members_base64: Vec<String>,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::delete_set_members(state.inner(), &connection_id, &key, &members_base64).await
}

#[tauri::command]
pub async fn redis_set_list_item(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    index: i64,
    value_base64: String,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    values::set_list_item(state.inner(), &connection_id, &key, index, &value_base64).await
}

#[tauri::command]
pub async fn redis_push_list_item(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    value_base64: String,
    tail: bool,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::push_list_item(state.inner(), &connection_id, &key, &value_base64, tail).await
}

/// 按下标删除。Redis 没有这个命令，后端用 Lua 把 LSET 哨兵 + LREM 包成原子操作 ——
/// 分两条命令发的话，中间的并发写会让 LREM 删到别的元素上。
#[tauri::command]
pub async fn redis_delete_list_item(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    index: i64,
) -> AppResult<bool> {
    let key = decode_key(&key_base64)?;
    values::delete_list_item(state.inner(), &connection_id, &key, index).await
}

#[tauri::command]
pub async fn redis_add_zset_member(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    member_base64: String,
    score: String,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    values::add_zset_member(state.inner(), &connection_id, &key, &member_base64, &score).await
}

#[tauri::command]
pub async fn redis_delete_zset_members(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    members_base64: Vec<String>,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::delete_zset_members(state.inner(), &connection_id, &key, &members_base64).await
}

/// XADD。`id` 是 `*` 或完整的 `<ms>-<seq>`；返回新条目的 ID。
/// 显式 ID 不大于 `last-generated-id` 时报翻译过的错误（`redis.stream_id_too_small`）。
#[tauri::command]
pub async fn redis_stream_add(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    id: String,
    fields: Vec<values::StreamFieldInput>,
) -> AppResult<String> {
    let key = decode_key(&key_base64)?;
    values::stream_add(state.inner(), &connection_id, &key, &id, &fields).await
}

/// XDEL。一次最多 10,000 个 ID，后端按 1000 个一块发；返回实际删除数。
#[tauri::command]
pub async fn redis_stream_delete(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    ids: Vec<String>,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::stream_delete(state.inner(), &connection_id, &key, &ids).await
}

/// XACK。`groupBase64` 与 `StreamGroup.name` 往返；ID 上限与分块同 `redis_stream_delete`。
/// 返回实际确认数（不在 PEL 里的不计）。
#[tauri::command]
pub async fn redis_stream_ack(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
    ids: Vec<String>,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::stream_ack(state.inner(), &connection_id, &key, &group_base64, &ids).await
}

/// XCLAIM … JUSTID（不递增投递次数）。`minIdleMs` 是乐观并发检查；返回认领到的 ID。
/// 目标消费者不存在时服务端会建出来。
#[tauri::command]
pub async fn redis_stream_claim(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
    consumer_base64: String,
    min_idle_ms: u64,
    ids: Vec<String>,
) -> AppResult<Vec<String>> {
    let key = decode_key(&key_base64)?;
    values::stream_claim(
        state.inner(),
        &connection_id,
        &key,
        &group_base64,
        &consumer_base64,
        min_idle_ms,
        &ids,
    )
    .await
}

/// XAUTOCLAIM … JUSTID，从 `start` 起扫 PEL、把闲置至少 `minIdleMs` 的认领给目标消费者。
/// 一次调用至多认领 `limit` 条、至多发有限的几轮；`next` 不是 `0-0` 时可以从它接着做。
/// 依赖能力 `xautoclaim`。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn redis_stream_autoclaim(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
    consumer_base64: String,
    min_idle_ms: u64,
    start: String,
    limit: usize,
) -> AppResult<values::StreamAutoclaimResult> {
    let key = decode_key(&key_base64)?;
    values::stream_autoclaim(
        state.inner(),
        &connection_id,
        &key,
        &group_base64,
        &consumer_base64,
        min_idle_ms,
        &start,
        limit,
    )
    .await
}

/// XNACK `mode` IDS …：把消息放回 PEL、清掉持有者，返回放回的条数。依赖能力 `xnack`。
#[tauri::command]
pub async fn redis_stream_nack(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
    ids: Vec<String>,
    mode: values::StreamNackMode,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::stream_nack(
        state.inner(),
        &connection_id,
        &key,
        &group_base64,
        &ids,
        mode,
    )
    .await
}

/// XGROUP CREATE（不带 MKSTREAM）。`startId` 是 `$`、`0` 或完整 ID。
/// 重名报 `redis.stream_group_exists`，key 不存在报 `redis.stream_key_missing`。
#[tauri::command]
pub async fn redis_stream_create_group(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
    start_id: String,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    values::stream_create_group(
        state.inner(),
        &connection_id,
        &key,
        &group_base64,
        &start_id,
    )
    .await
}

/// XGROUP DESTROY。返回组是否存在过（已不在时为 false，不报错）。
#[tauri::command]
pub async fn redis_stream_destroy_group(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
) -> AppResult<bool> {
    let key = decode_key(&key_base64)?;
    values::stream_destroy_group(state.inner(), &connection_id, &key, &group_base64).await
}

/// XGROUP SETID。`id` 是 `$`、`0` 或完整 ID；不动 PEL。
#[tauri::command]
pub async fn redis_stream_set_group_id(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
    id: String,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    values::stream_set_group_id(state.inner(), &connection_id, &key, &group_base64, &id).await
}

/// XGROUP DELCONSUMER。返回随之从 PEL 抹掉的待确认数。
#[tauri::command]
pub async fn redis_stream_delete_consumer(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
    consumer_base64: String,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::stream_delete_consumer(
        state.inner(),
        &connection_id,
        &key,
        &group_base64,
        &consumer_base64,
    )
    .await
}

/// XTRIM。`minId` 依赖能力 `xtrimMinId`，`policy`（不给就不写）依赖能力 `xtrimRefPolicy`；返回删除数。
#[tauri::command]
pub async fn redis_stream_trim(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    strategy: values::StreamTrimStrategy,
    threshold: String,
    approximate: bool,
    policy: Option<values::StreamRefPolicy>,
) -> AppResult<u64> {
    let key = decode_key(&key_base64)?;
    values::stream_trim(
        state.inner(),
        &connection_id,
        &key,
        strategy,
        &threshold,
        approximate,
        policy,
    )
    .await
}

/// XACKDEL `policy` IDS …：在这个组里确认并按引用策略删除，逐 ID 回结局。依赖能力 `xackdel`。
#[tauri::command]
pub async fn redis_stream_ack_delete(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    group_base64: String,
    ids: Vec<String>,
    policy: values::StreamRefPolicy,
) -> AppResult<Vec<values::StreamDeleteOutcome>> {
    let key = decode_key(&key_base64)?;
    values::stream_ack_delete(
        state.inner(),
        &connection_id,
        &key,
        &group_base64,
        &ids,
        policy,
    )
    .await
}

/// XDELEX `policy` IDS …：按引用策略删除条目，逐 ID 回结局。依赖能力 `streamRefPolicy`。
#[tauri::command]
pub async fn redis_stream_delete_ex(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    ids: Vec<String>,
    policy: values::StreamRefPolicy,
) -> AppResult<Vec<values::StreamDeleteOutcome>> {
    let key = decode_key(&key_base64)?;
    values::stream_delete_ex(state.inner(), &connection_id, &key, &ids, policy).await
}

/// SETBIT，返回这一位的原值。offset 超过 2³² − 1 报 `InvalidCommand`。
#[tauri::command]
pub async fn redis_set_bit(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    offset: u64,
    value: u8,
) -> AppResult<u8> {
    let key = decode_key(&key_base64)?;
    values::set_bit(state.inner(), &connection_id, &key, offset, value).await
}

/// PFADD。返回"基数是否变化"，前端据此决定要不要刷新计数。
#[tauri::command]
pub async fn redis_add_hll_elements(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    elements_base64: Vec<String>,
) -> AppResult<bool> {
    let key = decode_key(&key_base64)?;
    values::add_hll_elements(state.inner(), &connection_id, &key, &elements_base64).await
}

#[tauri::command]
pub async fn redis_set_key_ttl(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    mode: TtlMode,
    value: Option<i64>,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    values::set_key_ttl(state.inner(), &connection_id, &key, mode, value).await
}

#[tauri::command]
pub async fn redis_rename_key(
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
    new_key_base64: String,
) -> AppResult<()> {
    let key = decode_key(&key_base64)?;
    let new_key = decode_key(&new_key_base64)?;
    values::rename_key(state.inner(), &connection_id, &key, &new_key).await
}

#[tauri::command]
pub async fn redis_delete_keys(
    state: State<'_, AppState>,
    connection_id: String,
    keys_base64: Vec<String>,
) -> AppResult<u64> {
    let keys = decode_keys(&keys_base64)?;
    values::delete_keys(state.inner(), &connection_id, &keys).await
}

/// DB 列表。`CONFIG GET databases` 拿不到时（ACL / rename-command）
/// 后端自己退回 `INFO keyspace` 推断，前端不需要知道这条回退链。
#[tauri::command]
pub async fn redis_get_database_list(
    state: State<'_, AppState>,
    connection_id: String,
) -> AppResult<Vec<values::DatabaseInfo>> {
    values::get_database_list(state.inner(), &connection_id).await
}

#[tauri::command]
pub async fn redis_get_server_memory(
    state: State<'_, AppState>,
    connection_id: String,
) -> AppResult<values::ServerMemory> {
    values::get_server_memory(state.inner(), &connection_id).await
}

#[tauri::command]
pub async fn redis_cancel_task(
    state: State<'_, AppState>,
    task_id: String,
) -> AppResult<TaskStatusSnapshot> {
    crate::services::task::cancel_task(state.inner(), &task_id).await
}

#[tauri::command]
pub async fn redis_get_task_status(
    state: State<'_, AppState>,
    task_id: String,
) -> AppResult<TaskStatusSnapshot> {
    crate::services::task::get_task_status(state.inner(), &task_id).await
}

/// 暂停 / 恢复一个任务（窗口隐藏时暂停、显示时恢复的后端半边）。
///
/// 暂停是**运行时标志**而不是新的任务状态，理由见
/// `services/task/registry.rs` 的 `set_task_paused`。目前只有扫描任务
/// （`search_keys` / `load_all_keys`）在页间检查它。
#[tauri::command]
pub async fn redis_set_task_paused(
    state: State<'_, AppState>,
    task_id: String,
    paused: bool,
) -> AppResult<TaskStatusSnapshot> {
    crate::services::task::set_task_paused(state.inner(), &task_id, paused).await
}

#[tauri::command]
pub async fn redis_start_load_all_keys(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    options: KeyScanTaskOptions,
) -> AppResult<TaskStarted> {
    crate::services::task::start_load_all_keys_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        options,
    )
    .await
}

#[tauri::command]
pub async fn redis_start_search_keys(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    options: KeyScanTaskOptions,
) -> AppResult<TaskStarted> {
    crate::services::task::start_search_keys_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        options,
    )
    .await
}

#[tauri::command]
pub async fn redis_start_batch_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    options: BatchDeleteTaskOptions,
) -> AppResult<TaskStarted> {
    crate::services::task::start_batch_delete_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        options,
    )
    .await
}

#[tauri::command]
pub async fn redis_start_batch_ttl(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    options: BatchTtlTaskOptions,
) -> AppResult<TaskStarted> {
    crate::services::task::start_batch_ttl_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        options,
    )
    .await
}

#[tauri::command]
pub async fn redis_start_memory_analysis(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    options: MemoryAnalysisTaskOptions,
) -> AppResult<TaskStarted> {
    crate::services::task::start_memory_analysis_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        options,
    )
    .await
}

/// 位图全量计数的任务形态：1 MiB 一块 `BITCOUNT`，可取消、报进度。
#[tauri::command]
pub async fn redis_start_bitcount(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    key_base64: String,
) -> AppResult<TaskStarted> {
    let key = decode_key(&key_base64)?;
    crate::services::task::start_bitcount_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        key,
    )
    .await
}

#[tauri::command]
pub async fn redis_start_monitor(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
) -> AppResult<TaskStarted> {
    crate::services::task::start_monitor_task(task_event_sink(app), state.inner(), connection_id)
        .await
}

#[tauri::command]
pub async fn redis_start_subscription(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    options: SubscriptionTaskOptions,
) -> AppResult<TaskStarted> {
    crate::services::task::start_subscription_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        options,
    )
    .await
}

#[tauri::command]
pub async fn redis_start_import_keys(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    options: ImportKeysTaskOptions,
) -> AppResult<TaskStarted> {
    crate::services::task::start_import_keys_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        options,
    )
    .await
}

#[tauri::command]
pub async fn redis_start_import_commands(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    file_path: String,
) -> AppResult<TaskStarted> {
    crate::services::task::start_import_commands_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        file_path,
    )
    .await
}

#[tauri::command]
pub async fn redis_start_export_keys(
    app: AppHandle,
    state: State<'_, AppState>,
    connection_id: String,
    options: ExportKeysTaskOptions,
) -> AppResult<TaskStarted> {
    crate::services::task::start_export_keys_task(
        task_event_sink(app),
        state.inner(),
        connection_id,
        options,
    )
    .await
}

fn summarize_cli_for_log(command_line: &str) -> (String, String) {
    let Ok(args) = crate::services::cli::parse_cli(command_line) else {
        return ("".into(), "".into());
    };
    let Some(command) = args.first() else {
        return ("".into(), "".into());
    };
    let command = command.to_string();
    let args = crate::services::events::summarize_args(&command, &args[1..]);
    (command, args)
}

fn connection_status_event(
    connection_id: Option<&str>,
    connection_key: Option<&str>,
    connection_name: &str,
    status: &str,
    error: Option<&AppError>,
) -> ConnectionStatusEvent {
    ConnectionStatusEvent {
        connection_id: connection_id.map(str::to_string),
        connection_key: connection_key.map(str::to_string),
        connection_name: connection_name.to_string(),
        status: status.to_string(),
        error: error.map(AppError::payload),
    }
}

fn emit_connection_status(app: &AppHandle, event: ConnectionStatusEvent) {
    let _ = app.emit("redis://connection-status", event);
}

fn connections_path(app: &AppHandle) -> AppResult<PathBuf> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("connections.json"))
        .map_err(|err| {
            connection_store_error(ErrorCode::ConnectionStoreLoadFailed, err.to_string())
        })
}

fn connection_name_for_config(config: &ConnectionConfig) -> String {
    config
        .name
        .as_ref()
        .filter(|name| !name.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| format!("{}:{}/{}", config.host, config.port, config.db.unwrap_or(0)))
}

async fn emit_command_log(
    app: &AppHandle,
    state: &AppState,
    connection_id: &str,
    command: String,
    args: String,
    elapsed_ms: u128,
    status: &str,
) {
    let connection_name = state
        .sessions
        .lock()
        .await
        .get(connection_id)
        .map(|session| session.connection_name.clone())
        .unwrap_or_else(|| connection_id.to_string());
    let _ = app.emit(
        "redis://command-log",
        CommandLogEvent {
            connection_id: connection_id.to_string(),
            connection_name,
            command,
            args,
            elapsed_ms,
            status: status.to_string(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::{connection_status_event, effective_transient_secrets, summarize_cli_for_log};
    use crate::error::AppError;
    use crate::models::TransientSecrets;
    use crate::services::credential_store::SecretField;
    use crate::state::AppState;

    #[test]
    fn summarizes_cli_args_for_command_log() {
        let (command, args) = summarize_cli_for_log("AUTH 'secret'");

        assert_eq!(command, "AUTH");
        assert_eq!(args, "***");
    }

    #[test]
    fn builds_connection_status_event_without_secret_fields() {
        let event = connection_status_event(
            Some("session-1"),
            Some("stored-1"),
            "Production Redis",
            "failed",
            Some(&AppError::RedisConnectionFailed("refused".into())),
        );
        let serialized = serde_json::to_value(&event).unwrap();

        assert_eq!(event.connection_id.as_deref(), Some("session-1"));
        assert_eq!(event.connection_key.as_deref(), Some("stored-1"));
        assert_eq!(event.connection_name, "Production Redis");
        assert_eq!(event.status, "failed");
        let error = event
            .error
            .as_ref()
            .expect("a failed event carries the error");
        assert_eq!(error.code, "redis.connection_failed");
        assert_eq!(error.detail.as_deref(), Some("refused"));
        assert!(serialized.get("connectionId").is_some());
        assert!(serialized.get("connectionKey").is_some());
        assert!(serialized.get("connection_id").is_none());
        assert!(!serialized.to_string().contains("redis-secret"));
    }

    #[test]
    fn effective_transient_secrets_combines_cached_and_incoming_for_db_switch() {
        let state = AppState::default();
        assert_eq!(effective_transient_secrets(&state, "conn-1", None), None);

        // 首次只带 redisAuth；成功建连后会写进缓存，供切 DB（incoming 为 None）直接复用
        let first = TransientSecrets {
            redis_auth: Some("redis-pw".into()),
            ..Default::default()
        };
        let eff = effective_transient_secrets(&state, "conn-1", Some(&first)).unwrap();
        assert_eq!(eff.get(SecretField::RedisAuth), Some("redis-pw"));

        let version = state.transient_secrets_version("conn-1");
        state.merge_transient_secrets_if_unchanged("conn-1", version, &first);
        let reused = effective_transient_secrets(&state, "conn-1", None).unwrap();
        assert_eq!(reused.get(SecretField::RedisAuth), Some("redis-pw"));

        // 后续补传 sshPassword 时，不覆盖已缓存的 redisAuth
        let extra = TransientSecrets {
            ssh_password: Some("ssh-pw".into()),
            ..Default::default()
        };
        let combined = effective_transient_secrets(&state, "conn-1", Some(&extra)).unwrap();
        assert_eq!(combined.get(SecretField::RedisAuth), Some("redis-pw"));
        assert_eq!(combined.get(SecretField::SshPassword), Some("ssh-pw"));

        // 保存或删除连接清除缓存后，不再复用
        state.clear_transient_secrets("conn-1");
        assert_eq!(effective_transient_secrets(&state, "conn-1", None), None);
    }

    #[test]
    fn redis_open_stored_connection_argument_names_match_frontend_payloads() {
        let source = include_str!("redis.rs").replace("\r\n", "\n");

        assert!(source.contains(
            "pub async fn redis_open_stored_connection(\n    app: AppHandle,\n    state: State<'_, AppState>,\n    connection_key: String,\n    db: Option<i64>,\n    transient_secrets: Option<TransientSecrets>,"
        ));
    }
}

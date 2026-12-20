# Tsubasa Redis Manager 文档

协作硬约束见 [CLAUDE.md](../CLAUDE.md)。本目录描述系统**现在**是什么样、为什么只能是这样；
读文档与读代码应当得到同一个答案。

## 从任务进入

| 要做什么 | 先读 |
|---|---|
| 找代码入口、理解进程边界与前后端分层 | [architecture](architecture.md) |
| 运行、测试、e2e、CI 与发布、许可清单 | [development](development.md) |
| 改界面 | [frontend/visual-language](frontend/visual-language.md)，再读对应的 `frontend/` 专题 |
| 加或改界面文案、给后端错误加 code | [frontend/i18n](frontend/i18n.md) |
| 加或改 Tauri 命令 | [backend/ipc-contract](backend/ipc-contract.md) |
| 改连接、会话、集群路由 | [backend/sessions](backend/sessions.md)、[backend/cluster](backend/cluster.md) |
| 改连接存储、系统密钥链与凭据标志 | [backend/credentials](backend/credentials.md) |
| 功能依赖服务端版本、参数或模块；处理权限错误 | [backend/capabilities](backend/capabilities.md) |
| 改长耗时任务（扫描、批量、导入导出、克隆） | [backend/tasks](backend/tasks.md)；克隆另见 [backend/key-write](backend/key-write.md)；导入导出的界面见 [frontend/import-export](frontend/import-export.md) |
| 加或改编解码器 | [backend/codec](backend/codec.md) → [frontend/codecs](frontend/codecs.md) → [frontend/codec-formats](frontend/codec-formats.md) |
| 看下一步做什么 | [roadmap](roadmap.md) → [proposals/](proposals/)；未排期的在 [backlog](backlog.md) |

## 代码路径 → 文档

改到左列的路径，就在同一个提交里核对右列的文档。

| 代码路径 | 文档 |
|---|---|
| `src/`、`src-tauri/src/` 的目录划分与跨层边界 | [architecture](architecture.md) |
| `package.json` 脚本、`scripts/dev/`、`vitest.webkit.config.ts`、`.github/workflows/`、`.github/actions/`、`.vscode/`、`rust-toolchain.toml`、三处版本号（`package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`） | [development](development.md) |
| `src/components/sidebar/KeyTree.vue`、`src/components/sidebar/sidebarRows.ts`、`src/components/ui/VirtualTable.vue`、`src/lib/rowHeight.ts`、`src/lib/virtualScroll.ts`、`src/components/keys/viewers/JsonTree.vue`、`src/lib/jsonTree.ts`、`src/lib/monaco.ts`、`src/lib/monacoLoader.ts`、`src/components/stream/useTaskStream.ts` | [architecture](architecture.md)「性能敏感区」 |
| `src-tauri/src/commands/`、`src-tauri/src/services/values.rs` 与 `values/`、`src-tauri/src/services/redis_values.rs`、`src-tauri/src/services/key_type.rs`（类型归一）、`src-tauri/src/services/connection.rs`（`annotate_keys` 与 `get_key_meta` 的类型归一、`read_json_meta`）、`src-tauri/src/models.rs`、`src-tauri/src/error.rs`（`AppErrorPayload`、`CodedError`、`InvalidKey`）、`src-tauri/src/error_codes.rs`、`src-tauri/tests/redis_binary_keys.rs`、`src-tauri/tests/redis_stream_write.rs`、`src-tauri/tests/redis_stream_groups.rs`、`src-tauri/tests/redis_hash_field_ttl.rs`、`src-tauri/tests/redis_bitmap.rs`、`src-tauri/tests/redis_json.rs` | [backend/ipc-contract](backend/ipc-contract.md) |
| `src/api/`、`src/types/ipc.ts`、`src/lib/redisText.ts`、`src/lib/keyTypes.ts`（类型 id 的识别） | [backend/ipc-contract](backend/ipc-contract.md) |
| `src-tauri/src/services/connection.rs`、`src-tauri/src/services/readonly.rs`、`src-tauri/src/services/cli.rs`（`session_state_guard`、`blocking_wait`）、`src-tauri/src/error.rs`（`CliRejection`）、`src-tauri/src/state.rs`、`src-tauri/src/services/cluster.rs`（超时） | [backend/sessions](backend/sessions.md) |
| `src/stores/sessions.ts`、`src/components/dialogs/ConnectionDialog.vue` | [backend/sessions](backend/sessions.md) |
| `src-tauri/src/services/credential_store.rs`、`src-tauri/src/services/connection_store.rs`、`src-tauri/src/state.rs`（`transient_secrets`）、`src-tauri/src/models.rs`（`ConnectionSaveResult`、`TransientSecrets`）、`src-tauri/src/commands/connection_store.rs`、`src-tauri/src/commands/redis.rs`（`redis_open_stored_connection`）、`src-tauri/src/error_codes.rs`（`ConnectionStore*`）、`src/types/ipc.ts`（`SecretField`、`KeychainBackend`、`ConnectionSaveResult`、`TransientSecrets`、`connection_store.*`）、`src/stores/sessions.ts`（临时凭据重试）、`src/stores/ui.ts`（`promptSecrets`）、`src/components/dialogs/SecretPromptDialog.vue`、`src/components/dialogs/ConnectionDialog.vue`（保存降级提示）、`src/components/sidebar/KeyTree.vue`（临时凭据连接入口） | [backend/credentials](backend/credentials.md) |
| `src-tauri/src/services/capabilities.rs`、`src-tauri/src/services/connection.rs`（`probe_server`）、`src-tauri/src/state.rs`（`capabilities`、`capability_sink`）、`src-tauri/src/error.rs`（`PermissionDenied`、`CapabilityUnsupported`）、`src-tauri/src/services/json.rs`（`set_value` 的根路径写回）、`src-tauri/src/services/values.rs` 与 `values/`（`set_string_value`、`get_hash_entries`、`set_hash_field`、`set_hash_field_ttl`、`rename_hash_field`、`stream_trim`、`stream_autoclaim`、`stream_nack`、`stream_ack_delete`、`stream_delete_ex`）、`src/lib/capabilities.ts`、`src/i18n/*/capabilities.ts`、`src/styles/layout.css`（`.blocked-notes`）、`src/components/keys/viewers/ListViewer.vue`（删除的能力原因）、`src/components/keys/viewers/StringViewer.vue`（保存的能力原因）、`src/stores/sessions.ts`（`applyCapabilityChange`）、`src/api/events.ts`、`src-tauri/tests/redis_capabilities.rs`、`src-tauri/tests/redis_hash_save.rs`、`src-tauri/tests/redis_hash_field_ttl.rs`、`src-tauri/tests/redis_stream_groups.rs` | [backend/capabilities](backend/capabilities.md) |
| `src/stores/tabs.ts`、`src/components/shell/TabBar.vue`、`src/components/shell/useShortcuts.ts`、`src/lib/shortcuts.ts`、`src/lib/platform.ts`、`src/components/dialogs/SettingsDialog.vue`（快捷键表格）、`src/components/main/IdleState.vue` 与 `src/components/shell/TitleBar.vue`（快捷键文案）、`src/components/main/MainArea.vue`（`renderKey`）、`src/components/shell/StatusBar.vue`（内存读数入口）、`src/components/cli/`、`src/lib/lineEdit.ts`、`src/components/sidebar/Sidebar.vue` 与 `src/components/sidebar/KeyTree.vue`（搜索态的「在 Key 浏览器中查看」）、`src/lib/keyTree.ts`（`searchBoxBrowserPattern`） | [frontend/tabs](frontend/tabs.md) |
| `src/i18n/`、`src/components/ui/MarkedText.vue`、`scripts/dev/check-i18n.mjs`、`src/vitest.setup.ts`、`src/stores/settings.ts`（`language`、`applyToDocument` 的语言部分）、`src/main.ts`（设置 store 先于挂载）、`src/components/dialogs/SettingsDialog.vue`（界面语言） | [frontend/i18n](frontend/i18n.md) |
| `src/styles/tokens.css`、`src/styles/base.css`、`src/styles/overlay.css`（`.menu-cap.mono`）、`src/lib/icons.ts`、`src/components/ui/Icon.vue`、`src/components/ui/TypeDot.vue`、`src/components/ui/TypeChip.vue`、`src/stores/settings.ts`（`applyToDocument` 的字体替换） | [frontend/visual-language](frontend/visual-language.md) |
| `src/components/keys/TtlChip.vue`、`src/components/keys/TtlModePicker.vue`、`src/lib/ttl.ts`（`useTtlCountdown`、`useTtlDraft`、`ttlDraftProblem`、`ttlCommandFor`、`hashFieldTtlCommandFor`）、`src/lib/hashFieldTtl.ts`、`src/components/keys/viewers/HashViewer.vue`（字段 TTL：过期列、勾选、新增 / 编辑的过期语义）、`src/components/keys/viewers/HashFieldTtlCell.vue`、`src/components/dialogs/HashFieldTtlDialog.vue`、`src/components/dialogs/HashFieldAddDialog.vue`、`src/styles/table.css`（`.dt-fttl`）、`src/lib/format.ts`（`formatTtl`、`ttlState`）、`src/components/keys/KeyTab.vue`（TTL chip、重同步、归零确认、失效态）、`src/components/keys/useKeyMeta.ts` | [frontend/ttl](frontend/ttl.md) |
| `src-tauri/src/services/codec.rs`、`src-tauri/src/commands/native.rs`（`native_codec_*`） | [backend/codec](backend/codec.md) |
| `src/lib/codec/index.ts`、`src/lib/codec/types.ts`、`src/lib/codec/chain.ts`、`src/lib/codec/render.ts`、`src/lib/codecs.ts` | [frontend/codecs](frontend/codecs.md) |
| `src/components/keys/viewers/CodecPicker.vue`、`src/components/keys/viewers/ValueDrawer.vue`、`src/components/keys/viewers/StringViewer.vue`（解码链与保存） | [frontend/codecs](frontend/codecs.md) |
| `src/lib/codec/php.ts`、`src/lib/codec/msgpack.ts`、`src/lib/codec/protobuf.ts`、`src/lib/codec/pickle.ts`、`src/lib/codec/java.ts` | [frontend/codec-formats](frontend/codec-formats.md) |
| `src/components/dialogs/BatchTtlDialog.vue`、`src/components/dialogs/BatchDeleteDialog.vue`、`src/components/dialogs/KeyScopePicker.vue`、`src/lib/keyScope.ts`、`src/stores/ui.ts`（批量对话框目标）、`src/lib/ttl.ts`（条件 flag）、`src/styles/overlay.css`（`.bulk-*`） | [frontend/batch](frontend/batch.md) |
| `src/components/sidebar/KeyTree.vue`（批量入口）、`src/stores/sessions.ts`（`forgetPrefix`、`invalidateKeyspace`） | [frontend/batch](frontend/batch.md) |
| `src/components/dialogs/ExportDialog.vue`、`src/components/dialogs/ImportDialog.vue`、`src/lib/transfer.ts`、`src/stores/ui.ts`（`ExportTarget`、`ImportTarget`）、`src/api/native.ts`（`pickSavePath`、`pickOpenPath`）、`src/styles/overlay.css`（`.transfer-*`）；入口：`src/components/shell/TabBar.vue`、`src/components/sidebar/KeyTree.vue`、`src/components/browser/KeyBrowserTab.vue`（「导出…」） | [frontend/import-export](frontend/import-export.md) |
| `src/components/browser/KeyBrowserTab.vue`、`src/components/browser/useKeyAnalysis.ts`、`src/components/ui/VirtualTable.vue`（复选框列）、`src/stores/settings.ts`（`analysisMode`） | [frontend/key-browser](frontend/key-browser.md) |
| `src/lib/keyTree.ts`、`src/lib/redisKey.ts`、`src/styles/controls.css`（`.key-bin`、`.key-bin-pair`）、`src/styles/tree.css`、`src/lib/format.ts`（`formatPartialCount`、`formatApproxPercent`）、`src/stores/settings.ts`（`compactPaths`、`indentGuides`、`treeTtl`、`defaultTreeMode`） | [frontend/key-tree](frontend/key-tree.md) |
| `src/stores/sessions.ts`（展开态、搜索、前缀扫描与前缀权威、失效标记、`forgetPrefix`）、`src/components/sidebar/KeyTree.vue`（行网格、分段命中、计数徽标、TTL 标记、失效行、搜索态行、「在此搜索」「扫描此前缀」）、`src/components/sidebar/sidebarRows.ts`、`src/components/sidebar/Sidebar.vue`（模式切换与紧凑开关、漏斗弹层、搜索框、作用域 chip、窗口隐藏暂停） | [frontend/key-tree](frontend/key-tree.md) |
| `src-tauri/src/services/task.rs` 与 `task/`（`context.rs`：事件出口 `TaskEventSink`、`TaskCtx`、`spawn_task`；`batch.rs`：批量删除、批量 TTL、试算；导出与导入：`export.rs`、`import.rs`、`transfer.rs`、`csv.rs`、`failure.rs`；位图计数：`bitcount.rs`；`scan.rs`：`run_scan_task`、节流、`normalize_scan_count`、`normalize_scan_pattern`；`scan_estimate.rs`：`ScanProgressEstimator`）、`src-tauri/src/models.rs`（批量任务参数、导出与导入参数、`TaskEventItem::Key`、`TaskEventItem::BitCount`、`estimated_progress`、`TaskNotice`、`TaskFailure`、`FailureReason`）、`src/api/notices.ts`、`src-tauri/tests/redis_import_export.rs`、`src-tauri/tests/redis_binary_keys.rs`、`src-tauri/tests/redis_task_runs.rs`、`src-tauri/src/commands/redis.rs`（`task_event_sink`）、`src/components/shell/StatusBar.vue`（`taskLabel`、近似进度）、`src/i18n/*/shell.ts`（`taskType`） | [backend/tasks](backend/tasks.md) |
| `src/components/dialogs/KeyWriteDialog.vue`、`src/components/dialogs/KeyBytesInput.vue`、`src/components/dialogs/ByteRowsEditor.vue`、`src/lib/keyCreation.ts`、`src/stores/clones.ts`、`src/stores/ui.ts`（`openCreateKey`、`openCloneKey`）、`src/styles/keywrite.css`、`src/components/shell/StatusBar.vue`（「克隆任务」菜单） | [frontend/key-write-dialog](frontend/key-write-dialog.md) |
| `src-tauri/src/services/key_write.rs`、`src-tauri/src/services/clone_task.rs`、`src-tauri/src/services/connection.rs`（`open_transfer_runtime`）、`src-tauri/src/services/task/registry.rs`（`cancel_task` 的克隆分支）、`src-tauri/src/models.rs`（`ClonePhase`、`CloneTaskSnapshot`、`TaskEventItem::Clone`）、`src/api/notices.ts`（`cloneText`） | [backend/key-write](backend/key-write.md) |
| `src-tauri/src/services/json.rs`、`src-tauri/src/services/json_input.rs`、`src-tauri/src/services/values/full_value.rs`（`ValueRef::Json`）、`src-tauri/src/models.rs`（`JsonMeta::new`、`JsonTextBudget`）、`src-tauri/src/commands/redis.rs`（`redis_json_*`）、`src-tauri/tests/redis_json.rs` | [backend/json](backend/json.md) |
| `src/components/keys/viewers/JsonViewer.vue`、`src/components/keys/viewers/JsonTree.vue`、`src/components/keys/viewers/JsonTreeView.vue`、`src/components/keys/viewers/JsonCrumbs.vue`、`src/components/keys/viewers/JsonTextView.vue`、`src/components/keys/viewers/JsonTextDialog.vue`、`src/components/keys/viewers/JsonTextEditor.vue`、`src/components/keys/viewers/useJsonTree.ts`、`src/components/keys/viewers/useJsonTextDoc.ts`、`src/components/keys/viewers/JsonWriteDialog.vue`、`src/components/keys/viewers/JsonQueryView.vue`、`src/components/keys/viewers/useJsonQuery.ts`、`src/components/keys/viewers/useJsonWriteForm.ts`、`src/lib/jsonText.ts`、`src/lib/jsonWrite.ts`、`src/lib/monaco.ts`（`select`、`setMarker`）、`src/lib/redisValue.ts`（`prettyJson`）、`src/components/ui/Dlg.vue`（`fixedLayers`）、`src/styles/overlay.css`（`.dlg.is-fixed-host`）、`src/lib/jsonTree.ts`、`src/lib/virtualScroll.ts`、`src/styles/json.css`、`src/i18n/*/json.ts`、`src/components/keys/KeyTab.vue`（`json` 分发）、`src/components/keys/viewers/ValueDrawer.vue`（`emptyText`、未取回的措辞、`actions` 插槽） | [frontend/json-viewer](frontend/json-viewer.md) |
| `src/components/keys/viewers/HllViewer.vue`、`src/components/keys/KeyTab.vue`（HLL 分发、中性 tag、`HLL` 元信息格）、`src/styles/hll.css`、`src/styles/tokens.css`（`--hx-*`） | [frontend/hll-viewer](frontend/hll-viewer.md) |
| `src/components/keys/viewers/StreamViewer.vue`、`src/components/keys/viewers/StreamGroupsPanel.vue`、`src/components/dialogs/StreamAddDialog.vue`、`src/components/dialogs/StreamTrimDialog.vue`、`src/components/dialogs/StreamDeleteDialog.vue`、`src/components/dialogs/StreamAckDeleteDialog.vue`、`src/components/dialogs/StreamRefPolicyPicker.vue`、`src/components/dialogs/StreamClaimDialog.vue`、`src/components/dialogs/StreamConsumerPicker.vue`、`src/components/dialogs/StreamAutoclaimDialog.vue`、`src/components/dialogs/StreamNackDialog.vue`、`src/components/dialogs/StreamGroupCreateDialog.vue`、`src/components/dialogs/StreamGroupSetIdDialog.vue`、`src/lib/streamWrite.ts`、`src/lib/streamGroups.ts`、`src/lib/format.ts`（`formatDuration`）、`src/components/keys/KeyTab.vue`（`onChanged`、`onChangedInPlace`、`vanished`）、`src/styles/table.css`（`.stream-fields`、`.stream-groups-error`、`.sg-*`）、`src/styles/controls.css`（`.radio:disabled`） | [frontend/stream-viewer](frontend/stream-viewer.md) |
| `src-tauri/src/services/hll.rs`、`src-tauri/src/services/values/hyperloglog.rs`（`get_hll_count`、`add_hll_elements`、`inspect_hll`、`HLL_INSPECT_FETCH_LIMIT`）、`src-tauri/src/services/connection.rs`（`get_key_meta` 的 HLL 探针）、`src-tauri/src/services/readonly.rs`（`PFCOUNT`）、`src-tauri/src/models.rs`（`HllMeta`） | [backend/hll](backend/hll.md) |
| `src/components/keys/viewers/BitmapView.vue`、`src/components/keys/viewers/StringViewer.vue`（位图模式）、`src/lib/bitmap.ts`、`src/styles/bitmap.css`、`src/styles/tokens.css`（`--bm-*`）、`src/stores/tabs.ts`（`stringMode`）、`src/stores/ui.ts`（`ToastAction`）、`src/components/ui/Toasts.vue` | [frontend/bitmap-mode](frontend/bitmap-mode.md) |
| `src-tauri/src/services/executor.rs`、`src-tauri/src/services/task/scan_page.rs`（`KeyBatch`、`ScanPage`、`scan_cluster_one_page`）、`src-tauri/src/services/task/batch.rs`（`delete_key_chunk`、`apply_ttl_batch`、分块常量）、`src-tauri/src/services/task/export.rs`（`dump_key_chunk`、`EXPORT_CHUNK`）、`src-tauri/src/services/connection.rs`（`annotate_keys`、集群游标编解码、`scan_cluster_keys`） | [backend/cluster](backend/cluster.md) |
| `src-tauri/tauri.conf.json`（`app.windows`）、`src-tauri/capabilities/default.json`（`core:window:*`）、`src-tauri/src/lib.rs`（运行事件）、`src/components/shell/TitleBar.vue`、`src/components/shell/ResizeHandles.vue`、`src/App.vue`（`is-maximized`）、`src/styles/layout.css`（`.win`、`.rsz-*`、`.titlebar`、`.wctl`）、`src/api/native.ts`（窗口）、`src-tauri/src/commands/native.rs`（`native_minimize_window`、`native_toggle_maximize`） | [frontend/window](frontend/window.md) |

## 文档规范

### 按时态分三类

| 时态 | 内容 | 位置 | 生命周期 |
|---|---|---|---|
| 现在时 | 系统现在是什么样，以及为什么只能是这样 | `frontend/`、`backend/`、`architecture.md`、`development.md` | 与代码同一个提交修改，始终有效 |
| 将来时 | 未实现的设计、现状分析、排期 | `proposals/`、`roadmap.md`、`backlog.md` | 实现后并入现在时文档，提案删除 |
| 过去时 | 实现过程、返工、踩坑 | 提交信息；踩坑写在出事的那行代码旁 | 不进 `doc/` |

### 现在时文档的准入标准

- **每一句都能对照代码核验。** 「v0.1 有 X，结果 Y」改写成「没有 X：有了它就会 Y」——
  教训留下，故事去掉。
- **只写代码说不出的东西**：跨模块的约束、刻意不存在的东西、否决过的方案及理由。
  只涉及一个函数的理由写代码注释。
- **不复述会变的事实。** 命令清单、常量值、类型定义写「以 `xxx` 为准」，不抄一份。
  像素值、字号以 `src/styles/tokens.css` 为准，文档只写用途与变量名。
- **用符号名锚定代码，不用行号。**
- **不写版本号。** 「v0.3 已做」「片 4 落地时」属于过去时。
- **「不做」是正文的一部分。** 文档末尾可以有「不做」一节，写否决的方案与理由——
  它防的是刻意的缺席被当成疏漏补上。

### 引用约定

- 代码注释与文档互链写 `doc/backend/tasks.md「进度口径」`：文件路径 + 标题原文。
- **标题不编号。** 编号记的是写作顺序，插一节就全体漂移；标题文字可以 grep，改标题时一起改引用。
- 每份现在时文档开头一行写 `覆盖：` 列出它管的代码路径，并汇总进上面的对照表。

### 提案

`proposals/` 里的文档可以写现状分析与排期，允许随时间过时，因为它们活不长：
实现之后，设计部分改写成现在时并入 `frontend/` / `backend/`，提案本身删除。
放弃的提案同样删除，否决理由写进对应现在时文档的「不做」。

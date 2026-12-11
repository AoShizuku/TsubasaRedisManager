# 任务

覆盖：`src-tauri/src/services/task.rs` 与 `task/`（`context.rs`：事件出口 `TaskEventSink`、任务上下文 `TaskCtx` 与 `spawn_task`、计数 `TaskCounts`；`batch.rs`：批量删除、批量 TTL、试算；`bitcount.rs`：位图计数 `start_bitcount_task`、`count_bits_in_chunks`；导出与导入：`export.rs`（`start_export_keys_task`、`export_keys_to_file`、`dump_key_chunk`、`PartFile`）、`import.rs`（`start_import_keys_task`、`import_keys_from_file`、`classify_restore_error`、`start_import_commands_task`、`import_commands_from_file`）、`transfer.rs`、`csv.rs`、`failure.rs`；扫描任务：`scan.rs`（`run_scan_task`、`scan_pacing_delay`、`SCAN_TASK_PACING_CAP`、`normalize_scan_count`、`normalize_scan_pattern`）、`scan_estimate.rs`（`ScanProgressEstimator`）、`scan_page.rs`（`scan_and_annotate_one_page`））、`src-tauri/src/models.rs`（`BatchDeleteTaskOptions`、`BatchTtlTaskOptions`、`ExportKeysTaskOptions`、`ImportKeysTaskOptions`、`TaskEventItem::Key`、`TaskEventItem::BitCount`、`estimated_progress`、`TaskNotice`、`TaskFailure`、`FailureReason`）、`src/api/notices.ts`、`src-tauri/tests/redis_import_export.rs`、`src-tauri/tests/redis_bitmap.rs`、`src-tauri/tests/redis_binary_keys.rs`、`src-tauri/tests/redis_task_runs.rs`、`src-tauri/src/commands/redis.rs`（`task_event_sink`）、`src/components/shell/StatusBar.vue`（`taskLabel`、近似进度）、`src/i18n/*/shell.ts`（`taskType`）

长耗时、可取消、带进度的操作是**任务**：`redis_start_*` 注册一个任务、立即返回 `task_id`，
之后的进度与结局都走 `redis://task-progress` 事件，快照是 `TaskStatusSnapshot`。
入口先做完各自的前置校验（只读、能力、参数），不过的直接报给调用方、不注册任务；过了才由 `spawn_task`
注册、发首个事件、启动主循环。主循环的检查点、进度与结局都经 `TaskCtx`。
界面上的批量对话框见 [frontend/batch](../frontend/batch.md)，导入导出对话框见 [frontend/import-export](../frontend/import-export.md)，
集群下怎么发见 [cluster](cluster.md)。

## 事件出口

任务的事件出口是注入的 `TaskEventSink`：命令层把 `redis://task-progress` 的 `emit` 包成它传进 `start_*`
（`commands/redis.rs` 的 `task_event_sink`），克隆任务也是同一个出口。`AppHandle` 止于命令层，`services/` 不依赖 `tauri`——
没有窗口的 e2e 因此能传一个记录事件的 sink，经 `start_*` 入口驱动整个任务。

e2e：`tests/redis_task_runs.rs` 经 `start_*` 驱动批量删除、批量 TTL、扫描、内存分析、位图计数、导出导入、Monitor 与订阅，
断言终态、计数、完成摘要与取消行为。sink 只由任务持有，任务跑完它随之释放，测试据此知道任务结束了。

## 取消与完成

`redis_cancel_task` 当场把任务标成已取消（`cancel_task`），主循环在下一个检查点（`TaskCtx::stop_if_cancelled`）看到取消标志才收手；
检查点在每一批、每一页之前，在途的那一批照常落地，它的计数照常记进已取消的任务。

活干到头时有两种完成，按任务分：

- **以完成为准**（`TaskCtx::finish`，`mark_task_completed_with_notice`）：批量删除、批量 TTL、导入导出、位图计数、内存分析。
  除非已经失败，一律置完成并带上完成摘要——取消晚于最后一批到达时，活已经干完了，状态要对得上库里与磁盘上。
- **终态不被覆盖**（`TaskCtx::complete`，`mark_task_completed`）：扫描、Monitor、订阅。已经取消或失败的保持原样。

e2e：`tests/redis_task_runs.rs` 的 `a_batch_delete_cancelled_before_its_first_chunk_deletes_nothing`、
`a_cancel_that_arrives_during_the_last_chunk_still_completes_the_batch`。

## 完成摘要与失败原因

快照与事件上那句给人看的话是结构化的 `notice`（`TaskNotice`），句子由前端按 `kind` 出（`src/i18n/*/tasks.ts`）；
`message` 是它的英文兜底（`TaskNotice::fallback`）。`src/api/` 把快照与事件交给调用方之前，按 `notice` 把 `message`
换成当前语言的句子（`api/notices.ts`），所以前端各处读到的 `message` 就是要显示的那句话。

| `kind` | 何时 | 字段 |
|---|---|---|
| `failed` | 任务失败 | `error`：那个错误，**只带句子**（`sentence_only`：去掉 `detail` 与 `cause`） |
| `matched` | 试算完成 | `keys` |
| `ttlApplied` | 批量 TTL 有未变更或失败 | `succeeded`、`unchanged`、`failed` |
| `exported` / `importedKeys` | 导出 / 导入 Key 有已跳过或失败 | `succeeded`、`skipped`、`failed`、`firstFailure` |
| `importedCommands` | 导入命令文件有失败 | `failed`、`firstFailure` |
| `bitCountIncomplete` | 位图计数有块失败 | `failed`、`chunks`、`firstFailure` |
| `clone` | 克隆的进展 | `phase`、`bytes`、`error`，同 `CloneTaskSnapshot`，见 [key-write](key-write.md)「克隆的阶段」 |
| `cloneCancelling` | 取消克隆已获准，传输还没停 | — |

全部成功、没有要补充的时候 `notice` 为空。`firstFailure`（`TaskFailure`）是第一条失败的位置（导入的 `line`、
位图计数的 `bytes` 区间）与原因（`FailureReason`）：

- `raw`：外部原文——服务端的回复（错误码加正文，与 redis-cli 里看到的一样）或连接层的错误，取第一行、截断，不翻译；
- `error`：我们自己判出的错误（导入的行格式错 `import.csv_*`、CLI 拦截、命令无效），是一个 `AppErrorPayload`，
  命令文件里的只带句子，不回显命令原文；
- `skippedInTransaction`：命令文件里所在的事务块（`MULTI`）被拦下，这一行没有执行。

进度事件的 `notice` 随快照：完成摘要与失败原因先落进任务记录，再由事件带出去（`progress_event`）。

## 任务不是命令

批量删除、批量 TTL 是 task type（`batch_delete`、`batch_ttl`），不是语义化命令。命令层是
「一个用户动作 = 一个命令」的映射（[ipc-contract](ipc-contract.md)「一个用户动作一个命令」）；
批量要扫描、分块、可取消、报进度，它的正当形状是任务。往命令清单里塞一个「批量」，
命令层「不做业务编排」那条线就松了。

两个批量任务的参数同构（`BatchDeleteTaskOptions` / `BatchTtlTaskOptions`）：`keysBase64` 是勾选来的显式列表，
`patterns` 是匹配模式，对应界面上的两种作用范围；两者都为空时拒绝启动（`TaskInvalidRequest`）。

## 进度口径

所有任务共用 `TaskStatusSnapshot` 的三个计数 `processed` / `succeeded` / `failed`，任务里是同一个 `TaskCounts`。
**不为某一个任务加字段去污染所有任务**，所以每个任务要把自己的语义映射到这三个数上，
而且界面上的数字必须对得上。

### 批量 TTL：未变更是第三态

`EXPIRE` / `EXPIREAT` / `PERSIST` 回 `1` 表示真的改了，回 `0` 表示没改——key 不存在、条件没满足，
或者 `PERSIST` 时它本来就没有 TTL。**`0` 既不是成功也不是失败**（`TtlReplyOutcome`）：

| 字段 | 含义 |
|---|---|
| `processed` | 尝试过的 key 数 |
| `succeeded` | 回 `1`——真的改了 |
| `failed` | 报错，或那一格读不出整数 |
| `processed - succeeded - failed` | **未变更**，前端自己算 |

不这么分的话，勾了 100 个看到「成功 87」会让人以为漏了 13 个，然后去翻日志找一个不存在的 bug。
所以完成摘要（`batch_ttl_completed_notice`）与前端 toast 都把「未变更」写出来。

单条被拒（ACL、`rename-command`）记一次 `failed`，不中止任务：pipeline 开着 `ignore_errors`，
那一格读成 `None`；读不出的格子宁可算失败，也不把没设上的算成设上了（`ttl_reply_outcome`）。

### 导出与导入：已跳过是第三态

导出与导入沿用批量 TTL 的建模（同一个 `TaskCounts`，第三态是它的 `skipped`），第三态叫「已跳过」：

| 字段 | 导出 | 导入 |
|---|---|---|
| `processed` | 尝试过的 key 数 | 处理过的数据行（空行不算） |
| `succeeded` | 写进了文件 | `RESTORE` 成功 |
| `failed` | 那一格报错或读不出来（ACL、`rename-command`） | 行格式错，或服务端拒了这一行 |
| `processed - succeeded - failed` | **已跳过**：`DUMP` 回 nil 或 `PTTL` 回 -2，key 已经不在了 | **已跳过**：不覆盖时目标已存在（`BUSYKEY`） |

按模式导出时 key 在 SCAN 与 `DUMP` 之间过期是常态，记失败会让用户去查一个不存在的问题；
用户要的是「导出现在还在的 key」，这件事已经做到了。导入同理：没开覆盖，已存在的 key 原样留着正是用户选的。
与批量删除不报差值不同，这里**必须说出来**：导出的数字是文件里的行数，100 个只写了 87 行，不说就是「漏了 13 个」。
完成摘要（`export_completed_notice`、`import_completed_notice`）写出已跳过与失败的个数，有失败时附第一条原因；
全部成功时为空。
前端照批量 TTL 的做法自己算 `processed - succeeded - failed`，状态栏只显示 `processed`，不受影响。

### 批量删除：只报 succeeded

- `succeeded` 是 `DEL` 真正删掉的个数。
- `failed` 恒为 0：单条 `DEL` 失败会让整个任务判失败并中止。pipeline 那条路也保持这个语义——
  有一格读不出整数就整批返回 `Err`（`delete_key_chunk`）。
- `processed - succeeded` 是「扫到时还在、发 `DEL` 时已经不在了」（自然过期，或者别人先删了）。
  **这个差值不报。** 它与批量 TTL 的「未变更」不同：那里差值代表条件没命中，用户可能要改条件重来；
  这里那些 key 现在确实不在库里，用户想做的事已经做到了。界面不显示 `processed`，说了反而凭空造出
  一个要去查的疑问。真跑的完成摘要因此为空（`batch_delete_completed_notice`）。

### 扫描任务：只报命中数

`search_keys` / `load_all_keys` 的 `processed` 与 `succeeded` 都是**已返回的 key 数**，`total` 为空。
MATCH 模式下服务端只回命中的 key，**数返回值拿不到「已检查了多少个」**，所以不承诺一个拿不出来的分母：
界面上是「已找到 N 个」加不定进度。浏览态没有这个问题——不带 MATCH 时返回的就是全部 key，
「已加载 N / DBSIZE」是精确比值，见 [frontend/key-tree](../frontend/key-tree.md)「诚实信号」。

近似百分比走单独的 `estimated_progress`：只有扫描任务写它，其余任务恒为空，前端据此不显示百分比。
它由 `ScanProgressEstimator` 从 SCAN 游标估算：

- SCAN 游标是反转二进制迭代：把低 `bits` 位反转后随扫描单调递增，`rev_bits(cursor) / 2^bits` 即近似进度。
  位宽不用问服务端，首个非零游标的位宽就是表的位宽，扩表时观测到更宽的游标再抬高。
- 集群下对合成游标里的每个节点独立估算，按节点 DBSIZE 加权；合成游标里缺席的节点已扫完，计 100%。
  权重在首页之后的页间隙逐节点短持锁取一次——放进首页那次持锁交互，会把 N 个 RTT 串起来挡住同会话的交互命令。
  任一节点的 DBSIZE 取不到（ACL、`rename-command`）就**整体**退化为等权：真权重与凑出来的权重混在一起，比全部等权更歪。
- 失真来源：rehash 期间游标抖动、大批删除后表大小与 DBSIZE 脱节、集群权重只取一次。对外做单调不减（任务内高水位），
  抖动不外泄。**显示必须带「约」**（英文界面是 `~`），前端集中在 `formatApproxPercent`。
- **空页也发事件。** MATCH 稀疏时整页可能一个不中，这时只有估算在前进，不发的话「约 P%」就停住。
  有页间节流，本机全空页的最坏频率也只有每秒几百条，低于 Monitor。

e2e：`tests/redis_phase3a.rs` 的 `search_keys_task_page_loop_annotates_types_and_ttl_from_local_redis` 与
`tests/redis_phase2.rs` 的 `redis_cluster_scan_reads_keys_from_all_masters` 把真实服务端的游标喂进估算器，
断言单调不减、扫完收在 1.0。

### 位图计数：块是单位

`bitcount`（`start_bitcount_task`）给位图模式的「全量计数」用，只对超过 1 MiB 的值启动——更小的值有一条命令的
`redis_bitcount`，见 [ipc-contract](ipc-contract.md)「位图」。它是长耗时、可取消、带进度的操作，所以是任务。

- 启动时 `STRLEN` 一次定下长度并按 `values::BITMAP_CHUNK_BYTES` 切块（`values::byte_chunks`），逐块
  `BITCOUNT key start end`。类型不对（`WRONGTYPE`）在启动时就报给调用方，不注册任务。只读会话照常可用。
- 每块单独借一次连接，块与块之间交互命令可以插队。
- **进度口径**：`processed` 是已数过的块，`succeeded` 是数成功的块，`failed` 是服务端拒了的块；块数事先知道，
  所以 `total` 是总块数（其他按计数报进度的任务恒为空）。没有错误码的失败（断线、超时）直接判任务失败，
  同导入的 `classify_restore_error`。
- **结果不加字段**：`TaskEventItem::BitCount { ones, bytes }` 只在完成事件里出现，不往 `TaskStatusSnapshot` 加
  「1 的个数」——那会污染所有任务。有块失败时 `ones` 只是下界，完成摘要（`bitcount_completed_notice`）写出
  失败块数与第一条原因（带块的字节区间），前端标「计数不完整」。
- **分块不是原子的**：计数期间别人的写入可能只计入一部分，前端在结果旁如实标注「分块计数」。值被写短了，
  越界的块回 0，不算失败。

e2e：`tests/redis_bitmap.rs` 的 `chunked_bitcount_adds_up_to_the_whole_value`（1 压在块边界两侧，分块之和等于整值
`BITCOUNT`），主体 `count_bits_in_chunks` 与任务外壳分开，理由同「只读，主体与任务外壳分开」。

## 试算

试算 = **同一个任务、同一份参数**，只是 `dryRun: true`：走完全相同的模式解析、扫描、分块路径，
只在最后一步不发写命令（`delete_chunk_for_connection` / `apply_ttl_for_connection` 开头的 `dry_run` 分支），
`processed` 照常累加命中数，`succeeded` 保持 0，完成摘要是命中数（`matched`）。

用另一条扫描路径去数（比如 `search_keys` 任务）是错的：那是另一套扫描路径，口径会有细微差别，
而试算的**全部价值**就在于「试算出来的数字就是真会改的数字」。后端成本是一个 `if`。

- 参数校验照跑：批量 TTL 的试算同样过 `validate_ttl_spec`，参数无效时什么都不发。
- 只读会话上允许试算：它不写任何东西，「先看看影响多少」正是只读连接上会做的事。拒绝的是写，
  不是这个任务。见 [sessions](sessions.md)「只读属于会话」。

e2e：`tests/redis_phase5b.rs` 的 `dry_run_counts_without_deleting_anything`（试算后每个 key 都还在，
同一批在真跑时被删掉）、`tests/redis_phase5a.rs` 的 `batch_ttl_dry_run_counts_without_touching_anything`；
经任务入口走一遍的是 `tests/redis_task_runs.rs` 的 `batch_dry_runs_count_matches_on_a_readonly_session_and_touch_nothing`
（只读会话上真跑被拒、不登记任务，试算放行，完成摘要是命中数）。

### 试算是独立的任务类型

试算注册成 `batch_delete_dry_run` / `batch_ttl_dry_run`（`batch_task_type`），前端词典的任务名（`shell.taskType`）
给它们配「（试算）」。共用一个类型的话，点一下「试算」，状态栏就亮起「批量删除 正在运行」——
那一秒用户会以为自己点错按钮把库删了。代价是一个 `format!`。

## 模式原样

批量任务的模式**原样使用**（`batch_scan_pattern`）：只 trim，不补 `*`，两个批量任务与导出共用这一份（`batch_patterns`）。

> **界面上写的模式必须就是真正执行的模式。**

补 `*` 对 `matchPatternFor` 的产出无害（补成 `**`，`stringmatchlen` 会折叠连续星号），但对**手输**的模式
是静默扩大范围：想精确删掉 `cache:page:home` 这一个 key，真正执行的是 `cache:page:home*`，
`home:v2` 与 `homepage` 一起没了。这是「不要编数字」的另一面——也不要编模式。
e2e：`tests/redis_phase5b.rs` 的 `a_pattern_without_a_wildcard_deletes_exactly_one_key`。

**空模式丢弃**：空字符串会被 SCAN 当成「不带 MATCH」，那等于对全库动手，不该由一个没填的输入框触发。

模式里的 glob 元字符由谁转义见 [frontend/key-tree](../frontend/key-tree.md)「前缀生成模式必须转义 glob 元字符」：
从树的前缀生成时前端已经转义，手输的不转义，后端一律不碰。

## key 是原始字节

扫回来的 key 全程是原始字节（`KeyBatch.keys`）：批量删除、批量 TTL、导出发回服务端的就是扫到的那串字节，
显式列表的 `keysBase64` 解码后也一样；内存分析逐个 key 的 `MEMORY USAGE`（`memory_usage_for_connection`）同样。
事件项里的 key（`TaskEventItem::Key`、`TaskEventItem::Memory`）是 `RedisText`，非 UTF-8 的走 `base64`。
一个非 UTF-8 的 key 不会让一页或一个任务失败——清理一批脏 key 正是最需要这些任务的时候。
形状见 [ipc-contract](ipc-contract.md)「写入参数是字节」。

发回去的若不是原始字节，服务端不报错，只是落空：`EXPIRE` / `DEL` 回 0，`MEMORY USAGE` 回 nil、记成 0 字节；
集群下槽位按字节算，换了写法也就换了槽位。

e2e：`tests/redis_binary_keys.rs` 的 `batch_paths_carry_binary_keys_verbatim`（扫描、搜索、批量 TTL、按模式导出、
批量删除、再导入）、`memory_analysis_measures_binary_keys_by_their_bytes`（每个 key 都量到它本身、大小不为 0，
非 UTF-8 的以 `base64` 交回）；集群路由见 `cluster_batches_route_binary_keys_by_their_bytes`——按落点分组、
每个节点整批发一次，断言各主节点 `EXPIRE` / `DEL` 的 `rejected_calls` 不变，理由见 [cluster](cluster.md)「路由的验证看服务端」。

## 批量 TTL 的后端校验

`start_batch_ttl_task` 在注册任务之前过 `validate_ttl_spec`，拒绝三种形状：

- 相对 TTL 小于 1 秒——`EXPIRE key 0` 立刻删掉 key；
- 绝对时刻不晚于现在——`EXPIREAT` 一个过去的时间戳同样是立刻删除；
- 带条件的 `PERSIST`——它没有条件参数。

前端已经拦了前两种，**后端必须再拦一次**：前端拦不住的路径（以后的脚本入口、被改坏的前端）
会变成一次静默的百万级删除。

## 导出

`export_keys`（`start_export_keys_task`）把一组 key 的 `DUMP` 与 `PTTL` 写成 CSV，一行一个 key：
`<key 的十六进制>,<DUMP 的十六进制>,<PTTL 毫秒>`，永不过期写 `0`。TTL 是导出那一刻的**相对**毫秒，
导入时原样交给 `RESTORE`（不用 `ABSTTL`）：文件放了一天再导入，TTL 从导入时重新算起。

### 作用范围与批量任务同形

`ExportKeysTaskOptions` 与 `BatchDeleteTaskOptions` 同构：`keysBase64` 是勾选来的显式列表，`patterns` 是匹配模式，
走同一条模式路径（`batch_patterns`，见「模式原样」）——原样使用、空模式丢弃，两者都空时拒绝启动。
显式列表在前、模式在后；同一个 key 既被勾选又被模式命中时会写两行，导入时第二行按覆盖开关处理。

显式列表是 `keysBase64`，可以是任意字节。模式扫回来的 key 是原始字节（`KeyBatch.keys`），非 UTF-8 的 key 名一样导出，
见 [ipc-contract](ipc-contract.md)「写入参数是字节」。

### 按批 pipeline，落点一路留住

每批 key 一条 pipeline，每个 key 一条 `DUMP` 一条 `PTTL`（`dump_key_chunk`），扫描用批量任务那一份
`scan_page_with_nodes_for_connection`。集群下模式路径的每批来自同一个主节点，整批打给它；显式列表没有落点，
逐 key 一条两格的 pipeline 按它的槽位路由。形状与批量 TTL 相同，见 [cluster](cluster.md)「批量写：按节点整批或逐 key」。

分块（`EXPORT_CHUNK`）比批量 TTL 小一个量级：那边回包是一串 integer，这里每格是一个 key 的整个序列化值，
大小在发出去之前不知道，而一批回包要整块进内存、还要在响应超时之内传完。

pipeline 开着 `ignore_errors`：某个 key 的 `DUMP` 被 ACL 拒掉只记这一个 key 失败（`key_dump_from_replies`），
原因进完成摘要；key 已经不在了记「已跳过」，见「导出与导入：已跳过是第三态」；整批出错说明连接坏了，任务判失败。

### 边扫边写，完成才落地

行不攒在内存里：边扫边写到 `<outputPath>.part`（`PartFile`），扫完改名成目标文件。

- **取消或失败删掉 `.part`。** 取消的导出不留文件；目标路径上原有的文件在改名之前一直原样不动。
- 改名之前最后查一次取消（`export_keys_to_file`）。取消晚于这一刻到达时以完成为准：文件已经落地，
  状态要对得上磁盘，见「取消与完成」。

e2e：`tests/redis_import_export.rs` 的 `pattern_and_explicit_export_dumps_bytes_and_ttls_verbatim`、
`a_cancelled_export_leaves_no_file_and_keeps_the_old_target`，集群路由见
`cluster_export_and_import_route_every_command_to_the_node_that_owns_the_key`（看 `rejected_calls`）。

### 只读，主体与任务外壳分开

只读会话上照样能导出。主体 `export_keys_to_file` 与任务外壳分开：主体交回结局（`TransferEnd`：计数与第一条失败），
进度经 `ReportProgress` 交出去，外壳据此发事件。e2e 直接驱动主体、进度出口传 `()`，断言结局与落盘的文件。
导入的 `import_keys_from_file`、`import_commands_from_file` 同理。

## 导入 Key

`import_keys`（`start_import_keys_task`，参数 `ImportKeysTaskOptions`）读导出的 CSV，一行一条 `RESTORE`。
只读会话上拒绝启动；每一行取连接都过 `connection::writable_runtime`。

- **覆盖是显式开关，缺省不覆盖。** `replace: false` 时不带 `REPLACE`，目标已存在服务端回 `BUSYKEY`，
  按错误码认出来记「已跳过」，库里的值不动；`replace: true` 才带 `REPLACE`。缺省值必须是不会丢数据的那一边：
  导入一份旧备份，默认覆盖就是把线上新写的值静默换回旧的。
- **逐行读**（`BufReader`），不把整个文件读进内存。空行跳过、不计数。
- **单行失败不中止**：行格式错、服务端拒绝（payload 版本或校验和不对、ACL）记这一行失败，接着导下一行。
  完成摘要带第一条失败的行号与**服务端原文**（`import_failure_summary`、`redis_error_reason`），
  例如第 3 行的 `ERR DUMP payload version or checksum are wrong`——跨版本导入（高版本导出、低版本导入）
  最常见的就是这一句，换成「RESTORE failed」用户就无从下手。原文取服务端的错误码加正文，
  不用 redis-rs 的 `Display`（它把 `ERR` 写成 `ResponseError:`）。
- **没有错误码的失败中止任务**（`classify_restore_error`）：断线、超时之后每一行都会一样失败，
  而且每行都要等满响应超时。
- 集群下 `RESTORE` 是单 key 命令，按 key 的槽位路由。
- 取消时已经恢复的 key 留在库里：`RESTORE` 没有撤销。

e2e：`tests/redis_import_export.rs` 的 `export_then_import_restores_bytes_types_and_ttls`、
`import_skips_existing_keys_unless_told_to_replace_them`、`import_failures_carry_the_line_number_and_the_server_reason`。

## 导入命令文件

`import_commands`（`start_import_commands_task`，主体 `import_commands_from_file`）逐行读纯文本，
每个非空行走一次 `connection::execute_cli`——与 CLI 标签页同一条执行路径，只读与会话状态的拦截都在那一层：
`SELECT`、`MULTI`、`SUBSCRIBE` 这类会改会话连接状态的命令被拒（`redis.cli_command_rejected`，见
[sessions](sessions.md)「CLI 不能改会话的连接状态」），否则文件里一行 `SELECT` 会让后面的命令悄悄写进别的库；
阻塞命令同样走专用连接（同上「阻塞命令走专用连接」）。

- 单行失败记一次失败、接着执行下一行；没有「已跳过」，`processed = succeeded + failed`。
- **`MULTI` 被拒时整块不执行**：它之后到 `EXEC` / `DISCARD` 为止的行都计为失败、不发出去
  （`command_import_skipped_in_transaction_summary`）。逐条照跑就把事务拆成了非原子的写入，比整块失败更糟；
  没有 `EXEC` 的话一直到文件末尾，与服务端对未闭合事务的处理一致。
- 完成摘要（`command_import_completed_notice`）带失败条数与第一条失败的行号和原因；原因只取错误的句子
  （code 与 args），不带 detail、不回显命令原文（`command_import_failure_summary`）——命令行里可能有口令。
- 只读会话上拒绝启动。

e2e：`tests/redis_import_export.rs` 的 `command_import_rejects_select_and_keeps_every_command_in_the_session_db`
（另开一条 db1 的连接确认没有写过去）、`command_import_rejects_a_transaction_block_as_a_whole`。

## 扫到底的扫描任务

`search_keys`（搜索框、「在此搜索」）与 `load_all_keys`（「扫描此前缀」）是同一个循环 `run_scan_task`，只差任务类型：
逐页 SCAN 直到游标归零，每页结果经 `redis://task-progress` 流式回传。前端怎么消费见
[frontend/key-tree](../frontend/key-tree.md)「搜索」。

- **与会话共享 executor，按页加锁。** 交互命令在页间隙插队，干扰以一页为界。
- **暂停在页间、锁外等待**（`wait_while_paused`）：暂停中的任务不挡交互命令，等待期间取消照常生效
  （e2e：`tests/redis_task_runs.rs` 的 `a_paused_scan_waits_until_resumed_and_a_cancel_during_the_pause_still_lands`）。
- **取消令牌在页前、页后各查一次。** 一页 SCAN 服务端是毫秒级，在途的那页等它回来丢掉即可。
- **模式原样**：`normalize_scan_pattern` 只把空白归一成「不带 MATCH」，不补 `*`。搜索框的 `*词*` 包裹是前端的显式变换。
  扫描只读，所以空模式在这里就是扫全库，不像批量任务那样丢弃。
- **COUNT 独立于浏览路径。** 没给或给 0 时取 `normalize_scan_count` 的默认值；前端总是传设置项 `taskScanCount`，
  不用浏览路径的 `scanCount`。带 MATCH 时命中稀疏、回包小，大 COUNT 纯粹省往返，**不要把它调低到浏览路径的量级**。

### 事件项带 keyType

树的契约是「SCAN 返回的 key 自带类型」，任务路径与取值路径（`redis_scan_keys`）必须给出同一形状。
`scan_and_annotate_one_page` 逐页复用 `connection::annotate_keys`，在同一次持锁交互里 pipeline 一批 `TYPE`
（`withTtl` 时 `TTL` 同批），事件项 `TaskEventItem::Key` 带 `keyType`——与取值路径同一处归一的类型 id，
见 [ipc-contract](ipc-contract.md)「类型识别」。集群下每批 key 来自同一个主节点，
注解 pipeline 整批打回那个节点，见 [cluster](cluster.md)「Pipeline 必须说明落点」。
单格被 ACL 挡掉降级成空，不影响别的 key；整批失败说明连接层坏了，任务判失败。

e2e：`tests/redis_phase3a.rs` 的 `search_keys_task_page_loop_annotates_types_and_ttl_from_local_redis`。

### 节流：按占空比自适应

扫到底的总工作量与 `KEYS` 相同，但形态不同：`KEYS` 一条命令把事件循环挡住整个扫描时长，所有客户端一起陪葬；
串行 SCAN 每页之间隔一个往返，Redis 在间隙里服务别人，占用上界是 t_scan / (t_scan + RTT)。
WAN 上占空比天然低；**本机连生产实例时 RTT 近乎为零**，全速循环会把占空比推向 100%。

所以页间睡「上一页的实测耗时」（`scan_pacing_delay`），把本机占空比压回一半左右，封顶 `SCAN_TASK_PACING_CAP`：

- 计时在锁内起。锁等待是交互命令在用连接，不是服务端为这一页付出的开销，算进去会放大等待。
- 封顶是给 WAN 的：页耗时被 RTT 主导时占空比本来就低，不该再对着 RTT 翻倍等待。
- 最后一页（游标归零）不睡，任务立刻完成。

**不用固定间隔。** 固定间隔的代价随库的规模线性放大：3356 万 key 约 1.7 万页，每页固定睡 40ms 就是 11 分钟纯睡眠，
而扫描本身不到 1 分钟。搜索是用户盯着等的前台路径，等不起按最坏假设付费的间隔；自适应等待随实际开销缩放，
总时长约为实际工作量的两倍。

**也不用「调大 COUNT」代替节流。** COUNT 越大，单条 SCAN 挡事件循环越久，与节流要保护的目标相反；
而自适应节流下总时长与 COUNT 基本无关。

## 不做

- **批量做成语义化命令**，见「任务不是命令」。
- **试算借 `search_keys` 或另一条扫描路径来数**，见「试算」。
- **批量删除报「未变更」**，见「批量删除：只报 succeeded」。
- **批量模式自动补 `*`**，见「模式原样」。
- **搜索进度显示精确的「已扫 X / 总量」。** MATCH 下拿不到已检查数，游标估算只能标「约」，见「扫描任务：只报命中数」。
- **扫描任务用独立连接 + `CLIENT KILL` 取消。** 一页 SCAN 毫秒级，丢弃在途那页的响应即可；独立连接在这个项目里意味着
  再过一遍 SSH 隧道 / TLS 的生命周期。Monitor 走 `open_dedicated_client` 是因为长连接不能有响应超时，不是先例。
  COUNT 被调得极大、单页占锁过久时才值得重新评估。
- **固定间隔节流，或用调大 COUNT 代替节流**，见「节流：按占空比自适应」。

# 会话

覆盖：`src-tauri/src/services/connection.rs`、`src-tauri/src/services/readonly.rs`、`src-tauri/src/services/cli.rs`（`session_state_guard`、`blocking_wait`）、`src-tauri/src/error.rs`（`CliRejection`）、`src-tauri/src/state.rs`、`src-tauri/src/services/cluster.rs`（超时）、`src/stores/sessions.ts`、`src/components/dialogs/ConnectionDialog.vue`

会话是后端在 `redis_open_connection` / `redis_open_stored_connection` 时建立的运行态
（`state::RedisSession`）。**db、只读、凭据、SSH 隧道都在打开那一刻定死**，会话上存的是
当时那份配置的快照；之后改连接配置不会追溯到已开的会话。

## 会话是 DB 级的

- 一个会话对应 `(连接, db)`。展开 db3 会为它单独开一个会话；前端按
  `sessionKeyOf(connectionKey, db)` 去重（`stores/sessions.ts` 的 `openDb`）。
- 展开一个连接时按它配置的默认 db 打开，而不是无脑 db0。
- 集群只有 db0。
- 这决定了前端 store 的形状：key 列表、扫描游标、树、展开路径都按 sessionId 存。
  切 DB 不是在会话上切，是换一个会话。

### CLI 不能改会话的连接状态

CLI 与功能路径共用会话的 executor——一条多路复用连接。凡是改「这条连接的状态」的命令，都会波及
同一会话上的标签页与任务，而侧栏看起来一切正常。所以 `connection::execute_cli` 在碰会话之前就按
`cli::session_state_guard` 拒绝这些命令，回 `AppError::CliCommandRejected`（`redis.cli_command_rejected`），
前端的句子说明后果与去处：

| 命令 | 放行的后果（e2e 实测） | 去处 |
|---|---|---|
| `SELECT`、`RESET` | 侧栏还按原来的 db 记账，之后的读写落在别的库（`RESET` 切回 db0） | 侧栏展开对应 DB |
| `MULTI`、`WATCH` | 功能路径的写入被排进事务队列却**报成功**，读到的值是 `QUEUED`。`WATCH` 单独无害，但离开 `MULTI` 没有用处 | 写成一条 `EVAL` |
| `SUBSCRIBE`、`PSUBSCRIBE`、`SSUBSCRIBE`、`MONITOR` | 连接进入推送模式，之后的命令全被服务端拒绝 | 订阅 / Monitor 标签页 |
| `SYNC`、`PSYNC` | 连接变成复制流 | — |
| `QUIT` | 共用连接被关掉，正在飞的那条命令失败（之后自动重连） | 侧栏断开 |
| `CLIENT REPLY OFF` / `SKIP` | 之后每条命令都挂到响应超时；`SKIP` 让回包整体错一位，直到连接重建 | — |
| `HELLO <非 2>` | 切到 RESP3 后 `INFO` 回 verbatim string，侧栏的库 key 数与内存读数悄悄变空 | — |
| `AUTH`、`HELLO … AUTH` | 整个会话换成另一个用户；断线重连时 `ConnectionManager` 又用快照里的凭据，身份悄悄换回 | 编辑连接配置 |

- **与只读无关**，可写会话同样拒；判定先于只读检查，只读会话拿到的也是这句，而不是「这是写命令」。
- **拦在后端而不是前端**：命令导入逐行走 `execute_cli`，同样受保护，见 [tasks](tasks.md)「导入命令文件」。
- **按子命令与参数判**，大小写不敏感：`CLIENT REPLY ON`、只发 `HELLO` 或 `HELLO 2` 放行。
- **实测无害、放行的**：`CLIENT SETNAME` / `NO-EVICT` / `NO-TOUCH` / `TRACKING`（RESP2 下 TRACKING 必须
  REDIRECT 到别的连接）、集群的 `READONLY` / `READWRITE`。`SWAPDB` / `MOVE` 动的是数据，连接的 db 不变；
  脚本里的 `SELECT` 只影响脚本自身。
- **不支持 CLI 事务**：没有「CLI 里缓冲、EXEC 时原子提交」。需要原子执行就写成脚本。

每一条的理由写在 `cli::SessionStateRule` 旁。

拒绝是**规则加参数**，句子在前端词典：`args` 是 `command`（给人看的命令写法，大写，如 `CLIENT REPLY OFF`）、
`rule`（`CliRejection::rule`：上表的九条 `dbSwitch` / `transaction` / `pubSub` / `monitor` / `replication` / `quit` /
`clientReply` / `protocol` / `auth`，加下一节的 `unboundedBlock` / `sessionWait`）与 `limitSecs`（只有后两种有，是上限）。
`detail` 留空：句子里已经有命令名。句子不提「CLI」，因为命令导入的失败摘要也用它（[tasks](tasks.md)「导入命令文件」）。

### 阻塞命令走专用连接

在共用连接上，阻塞命令超时之后客户端不再等回包，但服务端那条连接仍然挂着，会话上之后的每条命令都排在它
后面超时，直到连接重建（实测 `BLPOP q 0`）。所以 `execute_cli` 按 `cli::blocking_wait` 分流：

- **`BLPOP` / `BRPOP` / `BRPOPLPUSH` / `BLMOVE` / `BLMPOP` / `BZPOPMIN` / `BZPOPMAX` / `BZMPOP`，带 `BLOCK` 的
  `XREAD` / `XREADGROUP`**：在一次性的隔离 runtime 上执行（`open_isolated_runtime`，与克隆的传输连接同一条
  建连路径，所以集群、哨兵、TLS、SSH 都支持；`open_dedicated_client` 不支持集群）。配置取自会话快照，
  同 db、同凭据；执行完即关。
- **响应预算 = 阻塞时长 + `REDIS_RESPONSE_TIMEOUT`**：服务端总是先于客户端超时回 nil。反过来，客户端先放弃
  而服务端随后弹出元素，那个元素就丢了。
- **超时为 0（无限等待）或超过 `CLI_BLOCKING_MAX`（300 秒）拒绝**：CLI 没有取消，无限等待没有出口；给上限
  而不是给预算截断，就是为了不出现上面那种丢元素。读不出来的超时按上限给预算，服务端会当场报错。
- **`WAIT` / `WAITAOF` 留在会话上**：它们等的是「本连接之前的写入」被复制，换到别的连接上就没有意义了。
  超时须在 `CLI_SESSION_WAIT_MAX`（10 秒，小于响应超时）以内，否则拒绝；等待期间会话上的其他命令排队。
- 只读判定照常先做：阻塞弹出与 `XREADGROUP` 是写命令，只读会话上照样被拒。

覆盖它们的 e2e：`tests/redis_basic.rs` 的 `writable_cli_rejects_select_and_feature_path_stays_on_session_db`、
`writable_cli_rejects_session_state_commands_and_feature_path_keeps_working`、
`blocking_cli_commands_wait_on_a_dedicated_connection`，`tests/redis_phase2.rs` 的
`redis_cluster_cli_blocking_commands_wait_on_a_dedicated_connection`。

## 只读属于会话

只读判定读的是会话上的 `readonly`，按流量分三处守：

- **功能路径的写命令**：`connection::writable_runtime` 在入口显式判会话状态（`services/values.rs`（含 `values/`）、
  `key_write.rs` 的每条写命令都从它拿 runtime）。读写性质在编译期就确定了，取值命令天生只读，
  不需要运行时猜。
- **写类任务**：导入（`task::ensure_session_writable`）、批量删除与批量 TTL、克隆的目标端，
  各自在启动时判。批量任务的**试算放行**（`start_batch_delete_task` / `start_batch_ttl_task` 里的
  `readonly && !dry_run`）：试算不写任何东西，拒绝的是写，不是这个任务——「先看看有多少」正是
  只读连接上会做的事。见 [tasks](tasks.md)「试算」。
- **CLI**：`services/readonly.rs` 按命令名匹配，「不在允许列表里就算写」。这种猜法只在 CLI
  站得住——输入是自由文本，除了命令名没有别的判据。**它只服务 CLI**，不要拿它管功能路径。
  允许列表（`READ_COMMANDS`）只收不论参数、子命令都只读的命令，模块的读命令（JSON 的 `JSON.GET`、`JSON.TYPE` 等）也在里面；
  读写混在一个命令名下的（`MEMORY`、`CONFIG`、`JSON.DEBUG`）不收，见「不做」。

前端两条硬约束：

- **`ConnectionOpened.readonly` 是前端唯一的只读依据。** 它进 `Session.readonly`，编辑控件
  一律照它禁用。不要从 `ConnectionSummary` 或编辑草稿再推断一遍——那是两套判断，会漂移，
  危险的方向是「界面能编辑、守卫也放行」：配置改成只读之后，之前开的会话仍然可写。
  连接行上的「只读」标签展示的是配置，不参与放行。
- **改完连接配置必须作废它已开的会话**（`ConnectionDialog.vue` 的 `save`：先关标签页，
  再 `sessions.closeConnection`）。侧栏折叠连接并不断开会话，所以「看起来没连着」也可能有
  活会话被复用。删除连接同样先断开再删。

覆盖这两条的 e2e：`tests/redis_values.rs` 的 `readonly_sessions_report_themselves_and_reject_writes`
（功能路径），`tests/redis_basic.rs` 的 `readonly_connection_rejects_write_commands`（CLI）。

## 能力属于会话

服务端身份与能力在建连时探测一次（`ConnectionOpened.server` / `capabilities`），存在会话的 runtime 上，
会话内只会被降级、不会变好，不跨会话缓存——要重新探测就重开会话，改完配置作废会话时自然发生。
前端只认会话上的那份。规则见 [capabilities](capabilities.md)。

## 超时

单机与集群的响应超时、建连超时都是**显式设的**，以 `connection::REDIS_RESPONSE_TIMEOUT`、
`REDIS_CONNECTION_TIMEOUT` 为准。redis-rs 的默认值两头都不合适：

- 单机默认响应超时 500ms。跨 WAN 时 RTT 就吃掉一大截预算，取值命令最多要搬回一个截断窗口，
  在有实际延迟的链路上不可能达标；症状是随机的 timed out，越大的 key 越必现。
- 集群默认响应超时是 `None`，一个卡住的节点会让界面永远等下去。

建连超时比响应超时短：连不上要快速失败，连上之后要有耐心。建连重试次数
（`REDIS_CONNECTION_RETRIES`）同样压低了，理由在常量旁。

## 专用连接

不是所有流量都走会话的 executor。会话的 executor 在一把锁后面，同一会话的命令串行：

- **Monitor / 订阅**走 `connection::open_dedicated_client` 的裸 client。它们是长连接，
  不能有响应超时，也不能占住会话。配置取自会话快照（`session_config`），所以与会话同 db、
  同凭据。集群会话不支持。
- **克隆传输**走 `connection::open_transfer_runtime`：独立的连接、SSH 隧道与更长的响应预算，
  一次大搬运不会把浏览会话的界面操作挡住。

## 不做

- **在现有会话上 `SELECT` 切库。** 功能路径里没有 `SELECT`，CLI 里的也会被拒。一个会话被多个标签页
  与任务共享，在它上面切库会让它们全部悄悄换到别的库，见「CLI 不能改会话的连接状态」。
- **给 `readonly.rs` 的允许列表加 `MEMORY` / `CONFIG` / `JSON.DEBUG`。** 功能路径本来就不经过它，没有需要；
  而这几个命令的子命令读写混合，开了洞，CLI 里手输的 `MEMORY PURGE`、`CONFIG SET`、valkey-json 的
  `JSON.DEBUG KEYTABLE-CORRUPT`（admin 子命令，故意改坏内部计数）跟着放行，
  除非再补一层子命令判断——为绕行方案再加一个绕行方案。`JSON.DEBUG` 在 `COMMAND INFO` 里整体标着 readonly，
  标记管不到子命令。
- **从连接配置推断只读**，见「只读属于会话」。

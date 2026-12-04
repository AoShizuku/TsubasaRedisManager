# 提案：Stream 消费组与 PEL 的管理

对应 [backlog](../backlog.md)「Stream 的消费组与 PEL 只能去 CLI 管」的 v2 / v3。实现后设计部分并入
[frontend/stream-viewer](../frontend/stream-viewer.md)、[backend/ipc-contract](../backend/ipc-contract.md)、
[backend/capabilities](../backend/capabilities.md)，本文删除。

## 现状

条目的 `XADD` / `XDEL` / `XTRIM` 已经有了。消费组页只读，只有 `XINFO GROUPS` 的四个字段，组名是 `String`。
删除与裁剪前会警告「待确认消息会悬空」，但没有办法先处理它们。

## 分四段交付

每段先后端、后界面，各自一个提交；前一段是后一段的地基。

| 段 | 内容 | 写操作 |
|---|---|---|
| 查看 | `XINFO CONSUMERS`、`XPENDING` 汇总与明细、`XINFO GROUPS` 补 `entries-read` / `lag` | 无 |
| 确认与认领 | `XACK`、`XCLAIM`（按勾选的 PEL 条目） | 改 PEL |
| 组管理 | `XGROUP CREATE` / `DESTROY` / `SETID` / `DELCONSUMER` | 改组；后两个会丢 PEL |
| 恢复与清理 | `XAUTOCLAIM`、`XNACK`（8.8）、`XACKDEL` / `XDELEX` 与 `XTRIM` 的引用策略（8.2） | 改 PEL、删消息 |

backlog 只写了 `XAUTOCLAIM`，这里补上 `XCLAIM`：「看是谁持有、认领给别的消费者」最自然的交互是在 PEL 明细里
勾几条认领，`XAUTOCLAIM` 是按闲置时间扫描式的批量认领，两者都要。

## 名字是字节

组名、消费者名在 Redis 里是任意字节，而它们要原样发回服务端（`XGROUP DESTROY`、`XCLAIM` 的目标消费者）。
所以读侧一律 `RedisText`，写侧一律 base64（`groupBase64`、`consumerBase64`），与 hash 字段名同一条规矩
（[backend/ipc-contract](../backend/ipc-contract.md)「写入参数是字节」）。`StreamGroup.name` 从 `String` 改成
`RedisText`；前端行键、命令参数都用 `base64Of(name)`，显示用 `textOf(name)`。

## 查看

### 命令

| 命令 | 形状 |
|---|---|
| `redis_get_stream_groups` | 不变，`StreamGroup` 改为 `{ name: RedisText, consumers, pending, lastDeliveredId, entriesRead?, lag? }` |
| `redis_get_stream_consumers` | `(connectionId, key, groupBase64) → StreamConsumer[]`：`{ name: RedisText, pending, idleMs, inactiveMs? }` |
| `redis_get_stream_pending_summary` | `(connectionId, key, groupBase64) → StreamPendingSummary`：`{ count, minId?, maxId?, consumers: { name: RedisText, count }[] }` |
| `redis_get_stream_pending` | `(connectionId, key, groupBase64, start, end, count, consumerBase64?, minIdleMs?) → StreamPendingEntry[]`：`{ id, consumer: RedisText, idleMs, deliveries }` |

- `entries-read` / `lag` 是 7.0 加的字段，`lag` 在服务端算不出时回 nil；`inactive` 是 7.2 加的，并且 7.2 改了
  `idle` 的含义（从「上次被投递」变成「上次尝试交互」）。三者都按「回复里有就填」处理，**不按版本号判断**。
- PEL 明细按 ID 升序，ID 区间分页，与条目分页同一个语义：续页从上一批最后一个 ID 开排他，`(` 前缀由后端
  `close_exclusive_bound` 换成相邻 ID（5.x / 6.0 不认 `(`）。`count` 有上限，越界报格式错。
- `minIdleMs` 是 6.2 的 `IDLE` 参数，登记能力 `xpendingIdle`（Redis 6.2、Valkey 全版本；未知时允许：
  老服务端对整条命令报语法错，不会静默过滤错）。`IDLE` 必须写在 `start` 之前。
- `deliveries` 可能是 `LLONG_MAX`（`XNACK FATAL` 的标记），超出 JS 安全整数，见「恢复与清理」。

### 界面

消费组页从一张只读表变成「组表 + 选中组的详情」：

- 组表可点行选中（当前组），多两列「已读条目」「滞后」，回复里没有时显示 `—`。
- 详情区在组表下方，两个分段：**消费者**（名字、待确认、闲置、未活跃）与**待确认消息**（ID、持有者、闲置、投递次数）。
  分段头上一行用 `XPENDING` 汇总写出「共 N 条，ID 范围 a … b」。
- 待确认消息表虚拟化（PEL 可能有几十万条），「加载更多」续页；筛选：按持有者（下拉，来自消费者列表）、
  最小闲置时间（`xpendingIdle` 不可用时置灰并原样显示 `reason`）。改筛选即重读。
- 闲置时间是时长，用界面已有的时长格式；数字列 `tabular-nums`。组名、消费者名、ID 等宽（它们是数据）。
- 刷新消费组时同时刷新详情；选中的组消失了（被别处删掉）就回到未选中。

## 确认与认领

| 命令 | 形状 |
|---|---|
| `redis_stream_ack` | `(connectionId, key, groupBase64, ids) → number`：`XACK`，返回实际确认数 |
| `redis_stream_claim` | `(connectionId, key, groupBase64, consumerBase64, minIdleMs, ids) → string[]`：`XCLAIM … JUSTID`，返回认领到的 ID |

- 与 `XDEL` 同样在命令内部分块，一次调用的 ID 数有上限；勾选只来自已加载的行。中途失败的处理同
  `delete_partial`：只报已确认的部分，第一块就失败原样返回原错误。
- **认领用 `JUSTID`**：不递增投递次数。从界面上把消息转给另一个消费者是管理动作，不是一次投递；
  而投递次数是死信判断的依据，管理员挪一次就加一，会让消息更早进死信。
- **`minIdleMs` 是乐观并发检查。** 认领对话框默认填「勾选行里最小的闲置时间」（读取时看到的）：闲置只会增长，
  除非消息在这期间被重新投递或被别人认领。所以这个默认值的含义是「只认领我看到之后没人动过的」。
  没认领到的（被确认了、被别人动过、条目已被删除——7.0 起这种会顺手从 PEL 清掉）由返回值的差额说出来。
- 目标消费者可以选已有的，也可以输入新名字：`XCLAIM` 会建出这个消费者。
- **确认（`XACK`）是危险操作**：消息从 PEL 移除，之后不会再投递给任何消费者，不可撤销；消息本身不删。
  按钮与确认框按危险操作处理。
- 两者成功后重读这个组的 PEL、消费者与组表：持有者与闲置时间都变了，就地改算不准。

## 组管理

| 命令 | 形状 |
|---|---|
| `redis_stream_create_group` | `(connectionId, key, groupBase64, startId)`：`startId` 是 `$`、`0` 或完整 ID |
| `redis_stream_destroy_group` | `(connectionId, key, groupBase64) → bool` |
| `redis_stream_set_group_id` | `(connectionId, key, groupBase64, id)`：`id` 是 `$` 或完整 ID |
| `redis_stream_delete_consumer` | `(connectionId, key, groupBase64, consumerBase64) → number`：返回随之丢弃的待确认数 |

- **不带 `MKSTREAM`**：查看器开着说明 key 在；key 刚被别处删掉时报错，不悄悄建一个空 Stream。
- 错误翻译：`BUSYGROUP` → `redis.stream_group_exists`，`NOGROUP` → `redis.stream_no_group`，key 不存在 →
  `redis.stream_key_missing`；格式类照旧在拼命令时就拒绝。
- 创建：起点三选一并写清后果——`$` 只收以后的新消息；`0` 把现有的全部消息重新投递给这个组；指定 ID 从它之后开始。
- **删除组**：整个组连同 PEL 一起丢弃。确认框写出该组此刻的待确认数（确认前重读），不论设置都弹。
- **设置 group ID**：对话框显示当前 `last-delivered-id`，按新旧 ID 比较写出后果：往回调，之间的消息会重新投递；
  往前调，之间的消息这个组再也收不到。不动 PEL。
- **删除消费者**：`XGROUP DELCONSUMER` 会把它持有的待确认消息直接从 PEL 抹掉，不转给别人。确认前重读消费者，
  待确认数大于 0 时不论设置都弹确认，并提示先认领；这时确认按钮是危险样式。

## 恢复与清理

### 批量认领闲置消息（`XAUTOCLAIM`，6.2）

`redis_stream_autoclaim(connectionId, key, groupBase64, consumerBase64, minIdleMs, start, limit)
→ { claimed: string[], deleted: string[], next: string }`

- 后端循环发 `XAUTOCLAIM … COUNT 100 JUSTID`，直到游标回到 `0-0`、认领数到 `limit`，或单次调用的轮数到上限；
  返回 `next` 让前端可以接着做（与 `redis_bitpos` 的 `scannedToByte` 同理：一次点击的耗时有界）。
- 回复是三元素（7.0 起第三个是被删条目的 ID，服务端已顺手把它们从 PEL 清掉）或二元素（6.2）；`deleted` 在 6.2 上恒空。
- 能力 `xautoclaim`（`XAUTOCLAIM` 存在即支持，未知时允许：不认的服务端报未知命令）。
- 界面：组级操作「认领闲置消息…」，填目标消费者、最小闲置时间、上限；结果写出认领数，以及「清理了 N 条已删除消息的悬空引用」。

### 释放（`XNACK`，8.8）

`redis_stream_nack(connectionId, key, groupBase64, ids, mode) → number`，`mode` 是 `silent` / `fail` / `fatal`。

`XNACK` 把消息放回组的 PEL、清掉持有者、把最后投递时间置 0（之后任何认领都能立刻拿到），并排到 PEL 头部
优先再投递。三种模式只差在投递次数：

| 模式 | 投递次数 | 界面文案方向 |
|---|---|---|
| `silent` | 减一，撤销这次投递 | 释放，不计为失败 |
| `fail` | 不变 | 释放，计为一次失败 |
| `fatal` | 置为 `LLONG_MAX` | 标记为永久失败 |

- 不发 `RETRYCOUNT` / `FORCE`：文档说明是内部参数。返回值是放回的条数，不在 PEL 里的不计。
- 能力 `xnack`（命令存在即支持，未知时允许）。
- `deliveries` 达到 `Number.MAX_SAFE_INTEGER` 及以上时显示为「永久失败」而不是一个失真的数字。

### 确认并删除、带引用策略的删除与裁剪（8.2）

8.2 的 `XACKDEL`、`XDELEX` 以及 `XTRIM` 的 `KEEPREF` / `DELREF` / `ACKED` 从根上处理「删条目让 PEL 悬空」：

| 策略 | 含义 |
|---|---|
| `keepRef`（默认） | 删除条目，保留所有组 PEL 里的引用——与 `XDEL` / 现在的 `XTRIM` 相同 |
| `delRef` | 删除条目，并从所有组的 PEL 里移除对它们的引用 |
| `acked` | 只删除已被所有组读取并确认的条目 |

- `redis_stream_ack_delete(connectionId, key, groupBase64, ids, policy) → StreamDeleteOutcome[]`（`XACKDEL`）；
  `redis_stream_delete_ex(connectionId, key, ids, policy) → StreamDeleteOutcome[]`（`XDELEX`）；
  `redis_stream_trim` 加可选 `policy`。`StreamDeleteOutcome` 是逐 ID 回复码的直译：`deleted`（1）、`missing`（-1）、
  `referenced`（2，因为还有引用没删）。**两个命令的回复码顺序在文档里写法不同，按码值译，不按位置猜**；
  认不出的码、格数不符都报错。
- 能力两项：`xackdel`（`XACKDEL` 存在即支持）、`streamRefPolicy`（`XDELEX` 存在即支持，同时管 `XTRIM` 的策略参数——
  两者同一个版本加入）。未知时都禁用：策略参数被不认的服务端拒绝时会大声报错，但「选了 `acked` 以为安全」
  的预期落空要靠能力守住，挡住的代价只是少一组选项。
- 界面：
  - PEL 明细的勾选动作加「确认并删除…」（`xackdel` 可用时），对话框选策略。
  - 条目页的「删除勾选」在 `streamRefPolicy` 可用时改用一个带策略选择的确认对话框，默认 `keepRef`（与不可用时
    行为一致）；有消费组警告时，警告句后面指向 `delRef`。不可用时保持现在的 `ui.confirm` 路径与 `XDEL`。
  - 「裁剪…」对话框在可用时多一组策略单选，命令形状预览同步。
  - 结果按结局计数写出：删了几条、几条因为还有引用没删、几条已不存在。

## 能力登记汇总

| 能力 | 判据 | 未知时 |
|---|---|---|
| `xpendingIdle` | `XPENDING` 参数，Redis 6.2 / Valkey 全版本 | 允许 |
| `xautoclaim` | 命令 `XAUTOCLAIM` | 允许 |
| `xnack` | 命令 `XNACK` | 允许 |
| `xackdel` | 命令 `XACKDEL` | 禁用 |
| `streamRefPolicy` | 命令 `XDELEX` | 禁用 |

每项随它的第一个用户一起提交，`tests/redis_capabilities.rs` 补矩阵结论。

## 测试

- 单元测试：命令拼装（`IDLE` 的位置、`IDS numids`、分块、策略 token）、回复解析（XINFO 字段缺省、XPENDING
  两种形状、XAUTOCLAIM 两元素与三元素、逐 ID 回复码）、错误翻译。
- e2e 新文件 `tests/redis_stream_groups.rs`，加入 `e2e.ps1` 的清单：老语法在 Redis 7 与 Redis 5 上各跑一次
  （同 `redis_stream_write.rs`）；`XAUTOCLAIM` 在 Redis 7；8.2 / 8.8 的命令在 Redis 8（`TEST_REDIS_8_PORT`，
  本地镜像是 8.12）；只读会话拒绝所有写命令；非 UTF-8 的组名与消费者名往返。

## 不做

- **`XGROUP CREATECONSUMER`**：认领给一个新名字时 `XCLAIM` 自己会建；一个空消费者没有用处。
- **`ENTRIESREAD`**：它是服务端算 `lag` 用的内部状态，手填只会把 `lag` 算错。
- **`XCLAIM` 的 `IDLE` / `TIME` / `RETRYCOUNT` / `FORCE` / `LASTID`、`XNACK` 的 `RETRYCOUNT` / `FORCE`**：文档标明是内部参数。
- **`XADD` 的 `KEEPREF` / `DELREF` / `ACKED`**：它们只作用于 `XADD` 的内联裁剪，而界面不做内联裁剪
  （[frontend/stream-viewer](../frontend/stream-viewer.md)「不做」）。`IDMP` 幂等生产与实时 `XREADGROUP` 留在 backlog。
- **从 PEL 行跳到条目**：PEL 里的 ID 可能早已不在已加载的条目页里，跳过去要按 ID 重新定位分页，另立一项。

# Stream 写路径 v1

> 提案。实现后按「落地去向」并入现在时文档，删除本文。

范围是 [roadmap](../roadmap.md) 的第一项：字段级选中与解码、`XADD`、勾选后 `XDEL`、`XTRIM`。
消费组的查看与管理（v2）、PEL 的恢复与清理（v3）仍在 [backlog](../backlog.md)「Stream 没有写路径」。

## 现状

| 位置 | 现在 | 缺什么 |
|---|---|---|
| `values::get_stream_entries`、`get_stream_groups` | 只读：ID 区间分页 + `XLEN`；`XINFO GROUPS` 取四个字段 | 写命令；字段值的完整值重取 |
| `values::ValueRef` | `string` / `hashField` / `listIndex` | Stream 字段的定位符 |
| `StreamViewer.vue` | 选中粒度是整条 entry，抽屉里是全部字段拼成的文本，`decodable=false` | 字段级选中、勾选、三个写入口；`readonly` prop 收了没用 |
| `StreamViewer.vue` `loadGroups` | 任何错误都当成「没有消费组」 | `XTRIM` / `XDEL` 的消费组警告要依赖它，必须分清「没有」与「读不到」 |
| `StreamViewer.vue` 计数 | 只显示已加载数加 `+` | 后端已回 `total`（`XLEN`），没用上；`XTRIM` 试算要它 |
| `key_write.rs` | 新建 key 时用 `XADD *` 写第一条，字段允许重名 | 已有 key 上追加 |

已有、可以直接复用的：`VirtualTable` 的复选框列与 `.dt-bulkbar`（[key-browser](../frontend/key-browser.md)「多选」）、
`ValueDrawer` 的重取横幅、`KeyWriteDialog` 的「字段 + 值」行编辑与 `KeyBytesInput`。

## 字段级选中

### 定位符用下标，不用字段名

Redis 允许一条 entry 里字段重名（`XADD k * a 1 a 2` 合法，`key_write.rs` 新建时也不去重），
按字段名定位会取到第一个同名字段。entry 写入后不可改，字段位置是稳定的，所以：

```
ValueRef::StreamField { key, id, index, field_base64 }
```

- 实现：`XRANGE key <id> <id> COUNT 1`，取第 `index` 对，上限 `FULL_VALUE_LIMIT`。
- `field_base64` 只用来**校验**：该位置的字段名对不上就报错，不返回别的字段的值。
  ID 不会被复用，但 key 被删掉再用显式 ID 重建（测试数据常见）时，同一个 `id + index` 会指向另一条内容。
- 条目不存在（已被 `XDEL` / `XTRIM`）时返回明确的错误，横幅照实说「条目已不存在」，
  **不能**像 `hashField` 取到 nil 那样回一个空值——空值在抽屉里看起来像「这个字段是空串」。
- `XRANGE` 是 entry 粒度的：`FULL_VALUE_LIMIT` 只保护 IPC，不保护网络。重取仍然是显式触发，
  与 [ipc-contract](../backend/ipc-contract.md)「完整值重取」一致。

### 抽屉里放字段小表，表格不做行展开

树与数据表的行高在 CSS 变量和虚拟化的 JS 常量里各固定一份，行展开要可变行高，和虚拟化冲突。所以：

- 点行仍然是选中 entry；`ValueDrawer` 加一个放在值区上方的插槽，`StreamViewer` 在里面放该 entry 的字段列表
  （字段名等宽，配字节数与截断标记）。点字段，下方显示该值并可解码。
- 选中 entry 时默认选中「与上一个 entry 同名的字段，没有就第一个」——连续翻看同一种消息时，
  不用每条都重新点一次 `payload`。
- 解码只解不编：Stream 不能改已有条目，抽屉里没有编辑入口。`decodable` 由此不再有 `false` 的调用方，删掉这个 prop。
- 字段列表不虚拟化：单条 entry 的字段数由生产者决定，通常是个位数。

## XADD

入口是工具条的「追加消息」，打开一个专门的对话框（`ui.prompt` 只有固定几格，装不下可变行数）。

- **字段行**复用新建 key 的行编辑：每格一个 `KeyBytesInput`（UTF-8 / Base64），允许重名，
  上限沿用 `key_write.rs` 的 `MAX_ROWS` 与 `MAX_INITIAL_BYTES`。行编辑从 `KeyWriteDialog` 抽成组件，两处共用。
- **ID** 默认 `*`；可填完整的 `<ms>-<seq>`，前端先按格式校验。
  显式 ID 必须大于该 Stream **生成过的**最大 ID（`last-generated-id`），被删掉的条目也算——
  所以「表里看到的最大 ID」不是判据。后端认出 `equal or smaller than the target stream top item`
  与 `must be greater than 0-0` 两条错误，翻成人话，不原样透出英文。
- key 刚被别处删掉时，`XADD` 会把它重新建出来。v1 接受这个行为，与 List 追加（`push_list_item`）一致，
  不用 `NOMKSTREAM`。
- 命令：`redis_stream_add(connectionId, key, id, fields)`，`fields` 是 base64 字段对，返回新 ID。
  走 `writable_runtime(…, "XADD")`。

## XDEL

- `VirtualTable` 打开 `selectable`，rowKey 是 entry ID。勾选与当前行是两套状态，沿用
  [key-browser](../frontend/key-browser.md)「多选」：点行看详情，复选框独占选择，Shift 范围选。
- 勾选时出现 `.dt-bulkbar`：「已选 N 条」「仅限已加载的 N 条」、「删除…」「取消选择」。
  「重新加载」与切换排序清空勾选，「加载更多」不清。
- 按钮 `dangerSolid`，写明条数（「删除 12 条消息」）。确认框跟随 `settings.confirmDelete`，与 Hash / Set 的单条删除一致；
  消费组有待确认消息时，确认框里加一句警告（见下文「消费组警告」），这时**不论设置如何都弹确认**。
- 只读会话下勾选照常可用，按钮置灰。
- 命令：`redis_stream_delete(connectionId, key, ids)`，后端校验每个 ID 是 `<ms>-<seq>`，
  按 1000 个一条分块发 `XDEL`，返回实际删除数（并发删掉的不计）。中途失败时报出已删除的条数。
  IPC 一次最多 10,000 个 ID：勾选只来自已加载的行，到这个量级已经是误操作。
- 不做「按 ID 区间删除」：那就是 `XTRIM MINID`。

## XTRIM

入口是工具条的「裁剪…」，对话框两种方式：

| 方式 | 含义 | 试算 |
|---|---|---|
| 保留最新 N 条（`MAXLEN`） | 删掉最早的 | 精确模式：`max(0, 当前长度 − N)` 条；近似模式：最多这么多 |
| 删除早于某 ID 的（`MINID`） | 按时间点删 | **不给数字**：没有按区间计数的命令，只能逐条读。显示「早于该 ID 的条目全部删除」，并给出已加载范围内最早的 ID 作参照 |

- 精确（`=`）与近似（`~`）可选，默认精确：界面上的裁剪要可预期；`~` 的价值在高频写入路径上，不在这里。
- 「当前长度」用打开对话框时刷新的 `XLEN`。试算只是提示，结果以返回的删除数为准。
- 按钮 `dangerSolid`；对话框本身就是确认，不再叠一层。
- `MINID` 要 Redis 6.2，走能力 `xtrimMinId`（见「能力」）；不可用时该选项置灰，提示原样用后端的 `reason`。
- 命令：`redis_stream_trim(connectionId, key, strategy, threshold, approximate)`，返回删除数。

## 消费组警告

`XDEL` 与 `XTRIM` 只删条目，不动消费组的 PEL：被删的消息如果还在某个组的待确认列表里，
消费者之后 `XCLAIM` / `XAUTOCLAIM` 拿到的是空条目。所以：

- 任一消费组 `pending > 0` 时，两个对话框都写出「N 个消费组共有 M 条待确认消息，删除后它们会悬空」。
- 消费组读取失败时**不能**当成「没有消费组」：说「消费组信息读取失败，无法确认是否会影响待确认消息」。
  这要求 `loadGroups` 先分清两者——`XINFO GROUPS` 对没有组的 Stream 回空数组，报错就是真的错了
  （`NOPERM` 照常走 `AppError::PermissionDenied`）。
- 8.2 的 `KEEPREF` / `DELREF` / `ACKED` 能从根上处理这件事，属于 v3。

## 写后刷新

`changed` 现在会让 KeyTab 递增 `revision`，视图重挂：加载过的页和滚动位置全丢。Stream 翻到第几页往往就是
用户正在看的位置，所以加一个就地更新的事件：

| 操作 | 视图自己做 | 发给 KeyTab |
|---|---|---|
| `XADD` | 用返回的 ID 取回那一条（`XRANGE id id`），最新在前时插到表头；最早在前且已加载完时追加到表尾，否则只更新计数 | `changedInPlace`：转正 + 刷新元信息，不重挂 |
| `XDEL` | 从表里移除这些行，清掉勾选与失效的当前行 | `changedInPlace` |
| `XTRIM` | 不处理 | `changed`：整体重挂 |

显式 ID 也必须大于 `last-generated-id`，所以新条目一定是最新的一条，插入位置不需要比较。

**删空不等于删 key。** Hash / List 删到空，key 随之消失；Stream 被 `XDEL` / `XTRIM` 删到 0 条，key 仍然在，
类型仍是 stream。视图显示「空 Stream（key 仍存在）」，Key 树不按「删光就裁掉」处理它。

## 能力

按「随第一个用户登记」，v1 只登记一项：

| id | 判据 | since | 未知时 |
|---|---|---|---|
| `xtrimMinId` | `Argument { command: "XTRIM" }` | Redis 6.2；Valkey `Always` | `Allow`：不支持时服务端报语法错误，不会静默删错 |

KeyDB、Dragonfly 没把握，不登记，按规则得 unknown。其余用到的都是 Redis 5.0 就有的形态（`XADD *` / 显式 ID、
`XDEL`、`XTRIM MAXLEN [~]`），不登记。分页的 `(id` 开区间已经由后端换成相邻 ID 发出，不依赖 6.2。

集群下三个写命令都是单 key，不涉及 `PipelineTarget` 与 CROSSSLOT；`XDEL` 分块后的每一条都落在同一个节点。

## 落地去向

| 内容 | 去向 |
|---|---|
| `StreamField` 定位符、校验与「条目不存在」 | [ipc-contract](../backend/ipc-contract.md)「完整值重取」的表格加一行，删掉「Stream 没有变体」那句，调用方加上 `StreamViewer` |
| 字段级选中、勾选与删除、裁剪对话框、消费组警告、写后刷新、删空不删 key | 新建 `doc/frontend/stream-viewer.md`，在 [README](../README.md)「代码路径 → 文档」登记 `StreamViewer.vue` 与新对话框 |
| `changedInPlace` 事件 | 同上；KeyTab 侧的处理写在 `onChanged` 旁 |
| 行编辑组件抽出 | [key-write-dialog](../frontend/key-write-dialog.md)「初始内容」 |
| `xtrimMinId` | `REGISTRY` 为准，`tests/redis_capabilities.rs` 补矩阵结论 |
| `decodable` prop 删除 | 只在 `ValueDrawer.vue` 的注释里，随 prop 一起删 |
| 需求条目 | [backlog](../backlog.md)「Stream 里的字段值解不了码」删除；「Stream 没有写路径」只留 v2 / v3；[roadmap](../roadmap.md) 移除本项 |

## 验证

- 单元测试：`full_value_command` 的 `StreamField`；XDEL 的 ID 校验与分块；XADD 错误翻译。
- e2e（`#[ignore]`，Redis 7 与 Redis 5 各跑一次）：
  - 字段重名的 entry 按下标重取到第二个同名字段；字段名不符、条目已删除时报错而不是回空值；
  - 显式 ID 小于 `last-generated-id`（含被删掉的最大条目）时得到翻译后的错误；
  - XDEL 返回实际删除数，含不存在的 ID；
  - XTRIM `MAXLEN` 精确删除数等于试算；`MINID` 在 Redis 5 上能力为 unsupported，在 7 上可用；
  - 删到 0 条后 `TYPE` 仍是 stream、`XLEN` 为 0。
- vitest：ID 格式校验、`MAXLEN` 试算、XADD 后的插入位置规则。

## 不做

- **编辑已有条目。** Redis 没有这个操作；「删旧加新」会换 ID，消费组与下游按 ID 记的位置全部失效。
- **表格行展开。** 见「抽屉里放字段小表」。
- **`<ms>-*` 半自动 ID**（7.0）、**XADD 内联裁剪**、**`NOMKSTREAM`**、**`XTRIM LIMIT`**：v1 没有用户，
  按规则不预先登记能力。
- **`MINID` 的删除数试算。** 只能逐条读整个区间，代价与删除本身同量级。
- **消费组的任何写操作**：v2 / v3。

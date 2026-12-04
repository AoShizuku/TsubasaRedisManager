# TTL

覆盖：`src/components/keys/TtlChip.vue`、`src/components/keys/TtlModePicker.vue`、`src/lib/ttl.ts`（`useTtlCountdown`、`useTtlDraft`、`ttlDraftProblem`、`ttlCommandFor`、`hashFieldTtlCommandFor`、`TTL_UNITS`、`TTL_PRESETS`）、`src/lib/format.ts`（`formatTtl`、`ttlState`）、`src/components/keys/KeyTab.vue`（chip 的位置与重同步、归零确认、失效态）、`src/components/keys/useKeyMeta.ts`（`missing`、只采纳最后一次请求）；Hash 字段 TTL：`src/components/keys/viewers/HashViewer.vue`（过期列、勾选、新增 / 编辑的过期语义）、`src/components/keys/viewers/HashFieldTtlCell.vue`、`src/components/dialogs/HashFieldTtlDialog.vue`、`src/components/dialogs/HashFieldAddDialog.vue`、`src/lib/hashFieldTtl.ts`、`src/styles/table.css`（`.dt-fttl`）

单 key 的 TTL 是一个 chip 加一个 popover。批量设置 TTL 是另一类操作（modal、条件 flag），
见 [batch](batch.md)「批量不是 for 循环」；两者共用 `TtlModePicker.vue` 与 `useTtlDraft`。
树与 Key 浏览器里的 TTL 见 [key-tree](key-tree.md)「树里默认不显示 TTL」与 [key-browser](key-browser.md)「TTL 列」。
Hash 字段各自的 TTL 见本文「Hash 字段 TTL」。

## TTL 是控件，不是元数据

TTL 和 `编码 listpack`、`slot 9241` 不是一类东西：

- **唯一会自己变化的**元数据，其余全是静态的；
- **唯一自带破坏性的**：归零 key 就消失，排查缓存问题时这是第一眼要看的；
- **唯一被高频修改的**：encoding 和 slot 只读；
- **它的缺席本身就是信号**：本该过期却显示「不过期」，是很常见的内存泄漏征兆。

所以它不和别的元信息一样做成灰色小字，而是一个**既是读数又是入口**的控件。

## 位置：操作组的最前面

```
user:profile:1002  [HASH]
9 字段 · 1.24 KB · 编码 listpack · slot 9241 · prod-east / db0

                            [⏱ 23:41:07 ▾]  │ [刷新][重命名][复制][⋯] │ [删除]
```

它是入口，所以放在右侧操作组里（`KeyTab.vue` 的 `.kh-act`）；元信息行不再重复 TTL。

## Chip 的状态

状态由 `ttlState` 判定，文案由 `formatTtl` 给出。

| 状态 | 呈现 | 说明 |
|---|---|---|
| 未知 | `—` | 元信息还没回来 |
| 不过期 | `不过期`，中性灰，界面字体 | `TTL` 返回 `-1`。它是状态词，不是数据 |
| 倒计时 | `23:41:07`，超过一天前置天数；等宽 + `tabular-nums` | 不用等宽数字的话每秒都在抖 |
| 即将过期 | 琥珀色 `--warn` | 剩余秒数不超过「即将过期阈值」（`ttlSoonThreshold`，设置 → 通用）。此时它应该是整个头部最扎眼的元素——它确实马上要消失了 |
| 已过期 | `已过期`，红色 | 本地倒计时归零，正在向服务端确认；确认 key 已不在就换成下面的失效态 |

元信息取回时 `TTL` 返回 `-2` 或 `TYPE` 为 none（`useKeyMeta` 的 `missing`），整个标签页换成「该 Key 已不存在」，
给「重新检查」与「关闭标签页」——不要继续显示一张陈旧的表。同时树上那一行标灰，见
[key-tree](key-tree.md)「失效的 key 标灰」。查看器里未保存的编辑会随之丢失，见 [backlog](../backlog.md)「Key 失效时未保存的编辑直接丢」。

## 点开是 popover，不是 modal

改 TTL 是高频、低风险操作，弹模态太重。

```
┌──────────────────────────────┐
│ 过期时间                      │
│  ○ 不过期            PERSIST │
│  ● 相对  [ 86400 ] [秒 ▾]    │
│  ○ 绝对  [2026-07-26 10:21]  │
│  快捷  5分 1时 1天 7天 30天   │
│ ──────────────────────────── │
│  到期于 2026-07-26 10:21:20  │
│  EXPIRE user:profile:1002 …  │
│              [取消]  [应用]   │
└──────────────────────────────┘
```

### 三个模式直接对应三条命令

| 模式 | 命令 |
|---|---|
| 不过期 | `PERSIST key` |
| 相对 | `EXPIRE key <seconds>` |
| 绝对 | `EXPIREAT key <unix-timestamp>` |

**把即将执行的命令原样显示在底部。** 这个工具的调性是把 Redis 的真相摊给你看，而不是包一层黑箱，
顺带也在教用户 Redis 本身。显示真相不等于由前端发命令：底部那行只是 `ttlCommandFor` 拼出来的预览，
真正执行的是 `redis_set_key_ttl`，前端只给模式和数值，命令由后端拼。

### 底部永远显示换算出的绝对时刻

TTL 最常见的翻车是单位和基准搞混——秒还是毫秒、从现在算还是从纪元算。无论用哪种输入方式，
底部都给出「到期于 …」这个人类可读的结果时刻，这类错误直接归零。换算集中在 `useTtlDraft`，
单 key 与批量共用，两边各算一遍的话，这类错迟早只在其中一边被修掉。

绝对时刻早于当前时间等于立即删除，不能悄悄通过：底部换成红字提示，「应用」置灰。
相对值同样校验**原始输入**（`ttlDraftProblem`）：`v-model.number` 清空数值框给的是空串，乘上单位是 0，
发给后端前的 `Math.max(1, …)` 会把它变成 1 秒——所以数值不是有限数、或换算后不足 1 秒时同样红字提示、置灰，
也不显示「到期于」。

### 其余细节

- **单位下拉**（秒 / 分 / 时 / 天，`TTL_UNITS`）避免心算。草稿里数值与单位分开存，填 `1 天` 重绘后不会变成 `86400 秒`；发给后端前才换算成秒。
- **快捷预设**（`TTL_PRESETS`）覆盖大多数场景，一次点击完成。
- 每次打开都按当前剩余值重建草稿，不残留上一次的输入。
- **只读会话**下 chip 照常显示读数（读值本身有价值），只是点不开，title 说明「该连接为只读模式」。
- **应用成功后 chip 立即切到新值**，不等下一次刷新；同时把预览页转正，见 [tabs](tabs.md)「写入即转正」。

## 倒计时在本地递减，不轮询服务端

每秒对每个打开的 key 发一次 `TTL` 是错的：开十个标签页就是 10 rps 的无谓流量，跨时区、时钟漂移时反而更不准。

`useTtlCountdown` 的做法：

1. 拿到一次 TTL，记下这个值与取到它的时刻；
2. 按单调时钟（`performance.now()`）本地递减渲染。不用墙钟，系统时间被调整时倒计时才不会跳变；
3. 只有正数才起每秒一次的定时器，`-1` / `-2` 是静态的。

读数在这些时机与服务端重新同步（都经 `KeyTab.vue` 重取元信息，新值进来倒计时就从新值重起）：

- 点刷新按钮；
- 对这个 key 的写操作成功之后（改值、重命名）；
- 批量任务结束、会话的 keyspace 版本号递增之后（批量可能正好覆盖了这个 key）；
- 切回这个标签页：主区只渲染活动标签页，切回来就是重新挂载、重新取元信息；
- 窗口重新获得焦点：别的客户端可能趁这段时间改了它。只有活动标签页挂着，所以只刷这一个，
  一次聚焦一条请求，不是轮询；距上次同步不到 2 秒就不发（来回切窗口）。
  只重取元信息，不重挂查看器 —— 已加载的页、滚动位置、编辑器内容不动，值本身变了仍要点刷新；
- 本地倒计时归零：去服务端确认 key 还在不在，`-2` 就切到失效态。

触发源不止一个，先发的响应可能后到，`useKeyMeta` 只采纳最后一次请求的结果，否则 chip 会被打回旧值。

### 归零后的确认

`TTL` 返回的是四舍五入的秒数：本地归零时服务端可能还剩不到 500ms，拿到的是 `0` 而 key 还在。所以：

- 归零后延迟约 600ms 再问，一般一次就拿到 `-2`；
- 服务端报 `0` 也当归零处理（`useTtlCountdown` 的 `onExpire`），它不会再倒数，只能再问一次；
- 连续确认封顶三次，别的刷新清零。别的客户端反复 `EXPIRE key 1` 时不该变成每秒一次的轮询，
  到顶后 chip 停在「已过期」，等下一次重同步。

## Hash 字段 TTL

Redis 7.4 / Valkey 9 起 Hash 的每个字段可以有自己的 TTL。Hash 查看器把它当成表格里的一列加两种入口
（单行 popover、勾选批量），规则尽量与 key 级一致，只在规模带来的差异上分开。

**只在能力 `hashFieldTtl` 的 `usable` 为真时出现**：过期列、勾选列、批量操作条、新增对话框的过期区块、
编辑对话框的说明、抽屉标题里的读数，全部如此。不可用时界面与没有这个功能时完全一样，不置灰占位——
低版本服务端上一列永远是 `—` 的读数只是噪音。能力在会话里被运行时降级时，这些东西随之消失。
能力的判定见 [backend/capabilities](../backend/capabilities.md)「三态与 `usable`」。

### 过期列

读数随每页一起取回（`HashEntry.ttl`），不另发请求。状态与文案沿用 key 级 chip（`ttlState`、`formatTtl`，
由 `fieldTtlView` 包一层），只是没有 chip 的边框与底色——表格内部不上色，只改字色：

| 读数 | 呈现 |
|---|---|
| 没取到（`null`，这一页取 TTL 失败） | `—`，最浅的灰 |
| `-1` | `不过期`，中性灰，界面字体（状态词，不是数据） |
| 正数 | `23:41:07`，等宽 + `tabular-nums` |
| 不超过「即将过期阈值」（`ttlSoonThreshold`） | 同上，`--warn` |
| 本地倒数归零，或取回的就是 `-2` | `已过期`，红色，界面字体 |

`-2` 是「取页与取 TTL 之间字段已经消失」。key 级的 `-2` 会把整个标签页换成失效态，字段级没有那一层，
所以和本地归零一样显示「已过期」。归零后**不去服务端确认**：一张表可能同时归零几十个字段，
逐个确认就是一阵请求；行留在表里显示「已过期」，下一次刷新它自然消失。

### 一个查看器一个 tick

倒计时的道理与 key 级相同（「倒计时在本地递减，不轮询服务端」），区别在规模：一张表上千行，
每行一个 `setInterval` 不可接受。所以：

1. 每一页数据到达时记下 `performance.now()`，跟着这一页的每一行走（`HashViewer` 的 `Loaded.at`）；
2. 整个查看器共用一个 1 秒 tick（`useCountdownClock`），每行渲染时用 `fieldTtlRemaining` 现算剩余秒数；
3. tick 只在 `countdownDeadline`（最后一个在倒数的字段归零的时刻）之前运行：没有在倒数的字段就不起定时器，
   最后一个归零后自己停，组件卸载时停。截止时刻只随数据变化重算，不随每秒的 tick 遍历整张表。

共享的 `now` 可能还停在上一次 tick、早于新一页的到达时刻，所以经过时间先夹到非负，否则新行会多出一秒。

### 单行修改

非只读会话下点过期单元格弹 popover（`HashFieldTtlCell.vue`），与 key 级 chip 同一套：`Pop` + `TtlModePicker`
+ `useTtlDraft`，每次打开按当前剩余值重建草稿，过去的绝对时刻红字拦下。底部预览换成字段版本的命令
（`hashFieldTtlCommandFor`）：

| 模式 | 预览 |
|---|---|
| 不过期 | `HPERSIST key FIELDS 1 field` |
| 相对 | `HEXPIRE key <seconds> FIELDS 1 field` |
| 绝对 | `HEXPIREAT key <unix-timestamp> FIELDS 1 field` |

草稿校验与 key 级同一个 `ttlDraftProblem`，另加一个上限：结果时刻不能晚于 9999-12-31 23:59:59 UTC
（`MAX_FIELD_EXPIRY_UNIX`，与后端同值，超出后端会拒绝）；key 级没有这条。三个字段入口（单元格、批量、新增）
提交时都用当下时刻再判一次（`problemNow`）：草稿的判断只随输入变化重算，popover 开着不动时绝对时刻可能已经滑到过去。

与 key 级一样，预览只是显示；执行的是 `redis_set_hash_field_ttl`，字段名送原始字节（`base64Of`），
不是 `textOf` 的展示文本。`TtlModePicker` 里 `PERSIST` 那个命令名提示在这里关掉（`hide-command-hints`），
免得和底部的 `HPERSIST` 对不上。

提交后按结局提示（`fieldTtlOutcomeNotice`）：`deleted`（到期时刻已过，服务端当即删了字段）与 `missing`
**明确说字段已经不在了**，用 `warn`；不管结局如何都刷新（`reset` + `changed`），字段不在了那一行也该消失。
只读会话下单元格照常显示读数，只是不可点，title 说明原因。

### 批量

能力可用且非只读时，表格打开复选框列（`VirtualTable` 的 `selectable`，规则见 [key-browser](key-browser.md)「多选」）。
有勾选时表格与抽屉之间出现 `.dt-bulkbar`：「已选 N 个字段」「仅限已加载的 N 个字段」「设置过期时间…」「取消选择」。
只读会话下没有可做的批量操作，复选框整列不出现。

「设置过期时间…」打开 `HashFieldTtlDialog.vue`，判据与 key 级批量 TTL 相同（[batch](batch.md)「批量不是 for 循环」）：
modal、条件 flag（`TTL_CONDITIONS`，选「不过期」时整块禁用——`HPERSIST` 没有条件参数）、到期时刻落在
即将过期阈值内时按钮变红并写出「N 个字段将在 X 内消失」。不同之处：

- **范围只限已勾选的已加载字段**，一次请求同步做完，不起后台任务；
- 条件不另看能力 `expireConditions`：`HEXPIRE` 从一开始就带 `NX` / `XX` / `GT` / `LT`，整个入口又只在 `hashFieldTtl`
  可用时出现；
- 完成后按结局汇总一条 toast（`summarizeFieldTtlOutcomes`）：「已设置 12，条件不满足 3，已不存在 1」。
  「已设置」总是写出，其余零项省略；有字段已不在时用 `warn`。没改成的那部分必须说出来，理由同
  [batch](batch.md)「结果反馈」。
- **失败也刷新**：后端每 1000 个字段一块，中途失败时前面的块已经生效。对话框把错误交给 `HashViewer`，
  关窗、报错并写明「部分字段可能已经改了」，然后照常刷新。

勾选按字段名的**原始字节**（`Row.id`，即 `base64Of(entry.field)`）记，表格的 rowKey 与当前行也认它，不认展示文本：
非 UTF-8 的 `0xff` 显示成 `ff`，会和 UTF-8 的字段 `ff` 撞名，勾一行两行都勾上，批量写改到没选的字段。
交给批量对话框的字段集合再按它去重——HSCAN 跨页可能把同一个字段返回两次。

刷新（任何重取第一页的操作：写成功、改搜索词）清空勾选；「加载更多」不清。

### 新增与编辑

- **新增字段**：能力可用时走 `HashFieldAddDialog.vue`，比原来的输入框多一个过期时间区块，默认「不过期」。
  选了过期时间，值与过期时间由后端一次原子写下（`setHashField` 的 `ttl`）；选「不过期」就不传 `ttl`，
  与普通保存同一条路径——同名字段其实已存在时，只更新值、保留它原有的过期时间，区块下的说明写明了这一点。
  能力不可用时仍是原来的 `ui.prompt`。
- **编辑字段**：对话框（`ui.prompt` 的 `note`）写明「保存会保留该字段原有的过期时间；改名后的字段沿用原来的到期时刻」。
  保留由后端负责，见 [backend/capabilities](../backend/capabilities.md)「Hash 保存」。
- 值抽屉的标题带上当前字段的读数（「字段 name · 剩余 00:12:03」），随同一个 tick 走。

## 不做

- **轮询服务端刷新倒计时。** 理由见「倒计时在本地递减，不轮询服务端」。
- **TTL 编辑做成 modal。** 单 key 的 TTL 高频、低风险；modal 留给批量，见 [batch](batch.md)「批量不是 for 循环」。
- **TTL 放回元信息行。** 它是控件，不是元数据，见「TTL 是控件，不是元数据」。
- **字段 TTL 归零后逐个去服务端确认。** 理由见「过期列」。
- **按模式改整个 Hash 的字段 TTL。** 要扫全量字段，得做成任务，见 [backlog](../backlog.md)「按模式批量改 Hash 字段的过期时间」。

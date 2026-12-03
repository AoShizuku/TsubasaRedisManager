# Stream 查看器

覆盖：`src/components/keys/viewers/StreamViewer.vue`、`src/components/dialogs/StreamAddDialog.vue`、`src/components/dialogs/StreamTrimDialog.vue`、`src/lib/streamWrite.ts`、`src/components/keys/KeyTab.vue`（`onChanged`、`onChangedInPlace`）、`src/styles/table.css`（`.stream-fields`、`.stream-groups-error`）

条目按 ID 区间分页，端点与 `XREVRANGE` 的反序由后端处理，见 [backend/ipc-contract](../backend/ipc-contract.md)
「参数形状按分页语义」。三个写命令（`XADD` / `XDEL` / `XTRIM`）的后端约定见同文「Stream 写命令」。

三个写入口（追加消息、裁剪、删除勾选）在只读会话下置灰并写明「该连接为只读模式」，不隐藏；
只读依据只认会话，见 [backend/sessions](../backend/sessions.md)「只读属于会话」。

## 字段级选中

一条 entry 有多个值，抽屉一次只看一个：点行选中 entry，抽屉值区上方是该 entry 的字段小表
（`ValueDrawer` 的 `above-value` 插槽），点字段，下方显示它的值，可解码、可「加载完整值」。

- **只解不编。** Redis 没有修改已有条目的操作，抽屉里没有编辑入口。
- 重取的定位符是 `streamField`，**按 entry 内下标定位**，字段名只交给后端校验：字段允许重名，
  按名字找回来的是第一个同名字段。对不上、条目已不存在时后端报错而不是回空值，见
  [backend/ipc-contract](../backend/ipc-contract.md)「完整值重取」。字段名走原始字节的 base64——
  界面上显示的十六进制不是字段名。
- 小表的「大小」列在值被截断时显示完整大小（`totalBytes`）：比的是字段有多大，不是取回了多少。
- 小表不虚拟化：一条 entry 的字段数由生产者决定，通常是个位数。

### 默认选中哪个字段

换到另一条 entry 时，默认选中**用户最后一次亲手点的那个字段名**，该 entry 里没有同名字段就选第一个。
连续翻看同一种消息时，不用每条都重新点一次 `payload`。

- 偏好只由点击更新（`pickField`）。经过一条没有该字段的 entry、落在第一个字段上，不会把偏好冲掉。
- 同一条 entry 内点过的字段按下标记，回到这条 entry 时仍是那一格——同名字段里点的是第二个，就还是第二个。

### 表格不做行展开

行展开要可变行高，而数据表的行高在 CSS 变量与虚拟化的 JS 常量里各固定一份
（[architecture](../architecture.md)「性能敏感区」）。字段明细因此放进抽屉，表格行只放一条压平的预览。

## 计数口径

条目总数是后端随每一页带回的 `XLEN`（`StreamPage.total`），不是「已加载数 +」。
子标签的计数在第一页回来之前退回已加载数，没读完时带 `+`；工具条写「已加载 N / 共 M」。

写操作之后计数各自更新，不等重读：`XDEL` 减去后端返回的实际删除数；`XADD` 用取回新条目那一页的 `XLEN`，
取回失败时 +1（新条目已经由某次续页带回表里时不加：那一页的 `XLEN` 已经算上了它）。

## 消费组读不到不等于没有

`XINFO GROUPS` 对没有消费组的 Stream 回空数组，所以**报错就是真的读不到**（含权限拒绝），不能当成「没有」。
消费组状态分 `loading` / `ok` / `error` 三态（`GroupsState`）：

- 子标签只在 `ok` 时显示组数；`error` 时消费组页照实写「消费组信息读取失败」并附错误原文。
- 删除前的警告据此改口，见「消费组警告」。说「没有」就是在替用户担保一件不知道的事。

## 删除勾选的条目

表格多选沿用 [key-browser](key-browser.md)「多选」：rowKey 是 entry ID，点行是看详情，复选框独占选择，
「当前行」与勾选是两套状态，Shift 范围选。

- 「刷新」与切换排序清空勾选与当前行（表换了一批），「加载更多」不清。
- 有勾选时出现 `.dt-bulkbar`：「已选 N 条」「仅限已加载的 N 条」、`dangerSolid` 的「删除 N 条消息」、「取消选择」。
  勾的只可能是已加载的行，这与 [batch](batch.md)「已加载不等于全部匹配」同理。
- 只读会话下勾选照常可用，只有删除按钮置灰。
- 删除前**重读一次消费组**：警告要反映此刻的 PEL，不是打开这个 key 时的。确认框跟随设置 `confirmDelete`，
  与 Hash / Set 的单条删除一致；**有消费组警告时不论设置都弹确认**，这句话必须被看到。
  警告用这次重读自己的结论，不读共享状态：等待期间若被刷新抢先，共享状态还是「读取中」，会被当成没有警告。
  等待期间表被刷新或换了排序（`epoch` 变了）就放弃删除：勾选已被清空，屏幕上看不到要删的是哪些。
- 成功后从表里移除**全部**勾中的 ID：返回数小于勾选数，说明差额已经被别处删掉，服务端上同样不在了。
  差额用 `warn` 通知说出来。
- 失败时**整体重读**：后端分块发 `XDEL`，中途失败时前面的块已经删了（第一块超时也可能已在服务端执行），
  表里哪些还在说不准。发送前就被拒的错误（ID 过多或不合法、只读、连接不存在）不重读，表仍然准确。

## 追加消息

工具条「追加消息」打开 `StreamAddDialog`。不用 `ui.prompt`：它的格子在打开时就定死，
没有增删行，也没有逐格的 UTF-8 / Base64 开关。
骨架与新建 Key 对话框相同（[key-write-dialog](key-write-dialog.md)「对话框」）：失败写在对话框里、不关窗。

- **ID** 默认 `*`。显式 ID 在前端只校验格式（`parseXaddId`，含拒绝 `0-0`）；它还必须大于该 Stream
  **生成过的**最大 ID，被删掉的条目也算，所以「表里看到的最大 ID」不是判据——这一条只有服务端知道，
  由后端报翻译过的错误，对话框原样显示。
- **字段行**是 `ByteRowsEditor`（`shape="pair"`），与新建 Key 的初始内容共用，见
  [key-write-dialog](key-write-dialog.md)「初始内容」。字段允许重名；行数与总字节上限与新建 Key 共用一份。
- 页脚写明「Key 不存在时会新建」：key 刚被别处删掉时，`XADD` 会把它重新建出来。

成功后视图用返回的 ID 取回这一条（`getStreamEntries(id, id)`），按 `streamInsertPosition` 放进已加载的表：

| 排序 | 已加载完 | 位置 |
|---|---|---|
| 最新在前 | — | 表头 |
| 最早在前 | 是 | 表尾 |
| 最早在前 | 否 | 不插，只更新计数：它落在还没加载的部分 |

新条目一定是最新的一条（显式 ID 也必须大于 `last-generated-id`），所以位置不需要比较 ID。

- 取回期间刷新或切换了排序（重读代数 `epoch` 变了）就不插：新表是追加之后读的，本来就带着它。
- 已经在表里（取回途中某次续页先把它带了回来）就不插第二次（`insertStreamEntry`）。
- 取回失败不报错：追加已经成功，表里缺这一条刷新就能看到。

## 裁剪

工具条「裁剪…」打开 `StreamTrimDialog`。入口按钮是普通样式：红色只用于危险操作本身，
危险色留给对话框里真正执行的按钮。打开前同样重读一次消费组。

| 方式 | 试算 |
|---|---|
| 保留最新 N 条（`MAXLEN`） | 精确模式：`max(0, 当前长度 − N)` 条；近似模式：最多这么多（`estimateMaxLenTrim`） |
| 删除早于某 ID 的（`MINID`） | **不给数字**，给出已加载范围内最早的 ID 作参照 |

- 「当前长度」是对话框打开时重新取的 `XLEN`。试算只是提示，结果以返回的删除数为准。
- 「保留条数」默认填当前长度，即**默认不删**：危险的数字要用户自己填。
- `MINID` 的阈值接受 `<ms>` 或 `<ms>-<seq>`（`parseMinId`），只写毫秒时服务端按 `<ms>-0` 处理；该 ID 本身保留。
- `MINID` 依赖能力 `xtrimMinId`：不可用时该选项置灰，提示原样用后端的 `reason`，
  见 [backend/capabilities](../backend/capabilities.md)「功能入口守卫」。
- 近似（`~`）可选，默认精确：界面上的裁剪要可预期，`~` 的价值在高频写入路径上，不在这里。
- 页脚用 `.bulk-cmd` 摆出命令形状（同 [batch](batch.md)「危险写在按钮上」），与后端实际发出的一致——
  精确模式不带运算符，理由见 [backend/ipc-contract](../backend/ipc-contract.md)「Stream 写命令」。
- 执行按钮 `dangerSolid`，文案写明后果（「删除最早的 N 条」「删除早于该 ID 的全部条目」）。
  **对话框本身就是确认**，不再叠一层 `ui.confirm`，同 [batch](batch.md)「不做」。

## 消费组警告

`XDEL` 与 `XTRIM` 只删条目，不动消费组的 PEL：被删的消息如果还在某个组的待确认列表里，
消费者之后 `XCLAIM` / `XAUTOCLAIM` 拿到的是空条目。所以删除确认框与裁剪对话框都带同一句警告（`pendingWarning`）：

| 消费组状态 | 警告 |
|---|---|
| 任一组 `pending > 0` | 「N 个消费组共有 M 条待确认消息，删除后它们会悬空」 |
| 读取失败 | 「消费组信息读取失败，无法确认是否会影响待确认消息」 |
| 没有组，或都没有待确认 | 不警告 |

`pending` 是整个组的待确认数，不是「被删的这几条里有多少在 PEL 里」——后者要逐条查 `XPENDING`，警告只说可能性。

## 写后刷新

各查看器写成功后发 `changed`，KeyTab 转正预览页、重取元信息并递增 `revision` 让视图重挂——加载过的页与
滚动位置全丢。Stream 翻到第几页往往就是用户正在看的位置，所以多一个就地更新的事件：

| 操作 | 视图自己做 | 发给 KeyTab | KeyTab 做 |
|---|---|---|---|
| `XADD` | 取回并插入新条目，更新计数（见「追加消息」） | `changedInPlace` | 转正、重取元信息，不重挂 |
| `XDEL` | 移除行，清掉勾选与失效的当前行，更新计数 | `changedInPlace` | 同上 |
| `XTRIM` | 不处理 | `changed` | 转正、重取元信息、重挂 |

`XTRIM` 走 `changed`：裁掉的是哪一段，表里算不出来（`MINID` 不知道条数，近似模式连 `MAXLEN` 的条数也不确定）。
两个事件都只在写成功后发，所以 KeyTab 侧都等价于「写入成功」（`afterWrite`）。

### 删空不删 key

Hash / List / Set / ZSet 删到空，key 随之消失，KeyTab 重取元信息时进入失效态。Stream 被 `XDEL` / `XTRIM` 删到 0 条，
**key 仍然在、类型仍是 stream**，元信息的 `missing` 不成立，视图显示「空 Stream（key 仍存在）」。
界面上任何「删光就等于 key 没了」的推断对 Stream 都不成立：key 在不在只看元信息，不看条目数。

## 不做

- **编辑已有条目。** Redis 没有这个操作；「删旧加新」会换 ID，消费组与下游按 ID 记的位置全部失效。
- **表格行展开。** 见「表格不做行展开」。
- **按 ID 区间删除。** 那就是 `XTRIM MINID`。
- **`MINID` 的删除数试算。** 没有按区间计数的命令，只能逐条读整个区间，代价与删除本身同量级。
- **`XADD` 的「结果待确认」。** 新建 Key 超时后禁止直接重试（[key-write-dialog](key-write-dialog.md)「结果待确认」），
  追加不做：用 `*` 时超时后重试可能写进两条，而追加没有可核对的东西——新 ID 由服务端生成、超时就拿不到，
  核对只能逐条比内容。与 List 追加（`push_list_item`）一致。显式 ID 重试是安全的，第二次会被判为过小。
- **`<ms>-*` 半自动 ID、`XADD` 内联裁剪、`NOMKSTREAM`、`XTRIM LIMIT`。** 没有用户；它们要新版本服务端，
  按规则不预先登记能力（[backend/capabilities](../backend/capabilities.md)「不做」）。
- **消费组的查看明细与任何写操作、PEL 的恢复与清理。** 见 [backlog](../backlog.md)「Stream 的消费组与 PEL 只能去 CLI 管」。

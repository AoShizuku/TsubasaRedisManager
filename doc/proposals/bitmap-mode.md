# Bitmap 模式

> 提案。实现后按「落地去向」并入现在时文档，删除本文。

范围是 [roadmap](../roadmap.md) 的「Bitmap 模式」：StringViewer 的「位图」查看模式，看位、找位、改位。
需求与取舍的来由见 [backlog](../backlog.md)「Bitmap」，视觉稿见 [fe_ref/08-bitmap.html](../fe_ref/08-bitmap.html)。

要解决的事：用 `SETBIT` 记的状态在 StringViewer 里是一串不可见字节，转成 hex 心算又容易数反
（字节内 offset 0 是最高位），代码把位写偏一格也看不出来。查单个已知 offset 不是目标——那是 `GETBIT` 一行的事。

## 现状

| 位置 | 现在 | 缺什么 |
|---|---|---|
| `values::get_string_value` | `STRLEN` + `GETRANGE 0 (limit-1)`，上限 `DEFAULT_VALUE_LIMIT` | 从任意字节起读一个窗口 |
| `values::set_string_value` | 整值 `SET … KEEPTTL` / 脚本 | 按位写；整值保存对位图既危险又多余 |
| `StringViewer.vue` | 模式 Seg 只有「纯文本 / JSON」（`language`）；非 UTF-8 的值显示 hex 并只读 | 位图模式；位图值多半不是 UTF-8，现在根本没有写路径 |
| `KeyTab.vue` | HLL 先于 StringViewer 分发；`changedInPlace` 已有（Stream 用） | — |

已有、可以直接复用的：`string_window_probe` 的 pipeline 形状、`PipelineTarget::Key`、`writable_runtime`、
`changedInPlace`、`@tanstack/vue-virtual`。

## 入口与模式切换

- 模式 Seg 扩成「纯文本 / JSON / 位图」。位图不是 Monaco 的语言，所以另起一个 `mode` 状态，不塞进 `language`。
- **不自动识别**：任意字节都能读成 bitmap，没有魔数。树、标签页、元信息头都还是 STRING，不加 tag。
- 位图读写的是**服务端原始字节**，编解码链不适用：位图模式下 `CodecPicker` 置灰并说明。
- 编辑器里有未保存的改动时「位图」置灰（title 写明先保存或撤销）：位图显示的是服务端的字节，不是编辑器里的文本。
- 离开位图模式时，若期间写过位，重新 `load()`——文本、解码链、二进制判定都要按新值重来。
- 编辑器区用 `v-show` 藏起而不是卸载，`BitmapView` 用 `v-if`：Monaco 冷启动贵，来回切不该重建。
- HLL 已经先于 StringViewer 分发到 `HllViewer`，所以位图模式碰不到 HLL key。**这个顺序是承重的**：
  对 HLL 做 `SETBIT` 就是 [hll-viewer](../frontend/hll-viewer.md)「首先是防损坏」要堵的那种损坏。
- 模式不持久化，只活在这个标签页里。

## 网格

新组件 `BitmapView.vue`，放在 `src/components/keys/viewers/`。

- **从左到右 offset 递增，每个字节最左一格是最高位**（掩码 `0x80`），与右侧 hex 的书写顺序一致。
  这是整个功能的核心：`SETBIT k 0 1` 之后 hex 是 `80` 而不是 `01`。
- 行首两列：行首 bit offset、字节 offset。右侧 hex 列，选中格所在字节的 hex 同步高亮。
- 每行 4 B / 8 B 两档：4 B 格子带 0 / 1 数字，适合逐位看小值；8 B 只画色块，适合看分布与「整体偏了一格」。
  值不超过 64 B 时默认 4 B，否则 8 B。
- 行等高、按行虚拟化。**行高与格子尺寸在 `tokens.css` 与虚拟化 JS 常量里各登记一份**，改一处要改两处，
  与树和数据表同一条规则（[architecture](../architecture.md)「性能敏感区」）。
- 网格**只画值里真实存在的位**：误点永远不会把值变长（见「扩展」）。

### 措辞：字节内位置叫「下标」

底部详情写 `字节 0 · 下标 3 · 掩码 0x10`，悬停提示写 `offset 12 · 字节 1 · 下标 4 · 值 1`，
详情里拆开的 8 格下标注 `0 … 7`。

**不写「第 N 位」**：中文的「第 N 位」是从 1 数的序数词，与从 0 起的下标冲突，等于在专治数反的界面上
再制造一次数反。也不加「（0 = 最高位）」之类的括注：掩码 `0x80` 对应下标 0，方向已经说清楚了，括注只是多读一层。

### 视觉

- 1 = 中性深灰（`--fg-2`），0 = 浅灰槽（`--bg-active`）。这是数据，不是强调。
- 选中、查找命中、hex 联动一律 `--accent`。
- 不用类型色（表格内部不上色），不用红（翻转不是危险操作；只有大幅扩展的确认框是）。
- offset、字节、hex 一律等宽并配 `tabular-nums`；列头与说明文字用界面字体。
- 格子尺寸与两档行高在 `tokens.css` 里还没有档位，实现时补上。

## 窗口读取

- 一次读 4,096 B（32,768 bit），窗口之间翻页，窗口内虚拟化。跳转与查找落到别的窗口时自动换窗。
- 位图模式与截断契约无关：文本模式下超过 `DEFAULT_VALUE_LIMIT` 的值是只读的（保存会丢掉没显示的部分），
  位图按窗口读、按位写，没有这个问题。所以**超长值与非 UTF-8 值在位图模式下都能看也能改**——
  这也是现在二进制 STRING 唯一的写路径。
- 窗口内 1 的个数在前端对已读字节 popcount，不发命令。
- key 已被删除时 `STRLEN` 为 0、`GETRANGE` 回空串：视图显示空状态，失效标记照常由 KeyTab 的元信息刷新负责。
  类型被换掉时 `GETRANGE` 报 `WRONGTYPE`，如实显示错误，不吞成空值（同 `windowed_string_value`）。

## 查找下一个 0 / 1

`BITPOS` 只能向后找，按字节给范围（`BIT` 单位是 7.0 才有的，这里不需要）：

1. 当前窗口里选中位之后的部分，在前端查。命中就不发命令。
2. 查不到，从窗口末尾的下一个字节起交给后端，后端按 1 MiB 一块发 `BITPOS key bit start end`，
   **每次调用最多扫 16 MiB**，返回命中位置，或「扫到哪里为止都没有」。
3. 前端在后一种情况下显示「之后 16 MiB 内没有 1」和一个「继续查找」，从断点接着找。

- **`end` 每次都显式给。** 不给 `end` 找 0 时，全 1 的值会返回「末尾之后」的越界位置，而不是 `-1`。
- 分块是为了不让一条命令扫过整个大值：`BITPOS` 在长串 0（或 1）上是 O(N) 的，阻塞服务端。
  每次调用设上限，是为了一次点击的耗时有界，不必为它开任务。

## 全量计数

- `STRLEN` 不超过 1 MiB：一条 `BITCOUNT`，命令 `redis_bitcount`。
- 更大的值走任务 `bitcount`：按 1 MiB 分块 `BITCOUNT key start end`，逐条发、可取消、报进度。
  它是长耗时、可取消、带进度的操作，按 [tasks](../backend/tasks.md)「任务不是命令」就该是任务。
  - 进度口径：`processed` = 已数的块数，失败的块计入 `failed`。
  - 结果放在完成时的 `TaskEventItem::BitCount { ones, bytes }`，不往 `TaskStatusSnapshot` 加字段
    （[tasks](../backend/tasks.md)「进度口径」）。
  - 分块不是原子的：计数期间的并发写入可能只计入一部分，结果旁如实标注「分块计数」。
- 整个值只有一个窗口时，窗口计数就是全量，不显示「全量计数」按钮。

## 写入

### 翻转

- **单击只选中，不写。** 翻转走详情里的按钮或 Space。`SETBIT` 立即落库，在生产连接上误点一下就是一次写入。
- 写完 toast 带「撤销」，撤销就是反向 `SETBIT`。
- `SETBIT` 返回原值。**原值与网格显示的不一致，说明别人改过这一位**：此时重读当前窗口，而不是只改一格。
- `SETBIT` 不动 TTL，不需要 `KEEPTTL` 那套保护。key 刚被别处删掉时 `SETBIT` 会把它重新建出来（没有 TTL）；
  接受这个行为，与 `push_list_item`、`XADD` 一致。
- 只读会话禁用翻转与扩展，查看与查找照常。后端照常由 `writable_runtime(…, "SETBIT")` 兜底。

### 扩展

`SETBIT` 写到值长度之外，会把字符串补零扩展到那个字节。这既可能是写偏，也可能是真实需要——
签到 key 只写过一天，要补第 15 天造测试数据。所以：

- 网格只画存在的位，**扩展只能从跳转框显式发起**。
- 跳转框输入值之外的 offset 时，底部行写明「当前 N B（最大 offset M）。offset X 在值之外，写入会补零扩展到 K B」，
  给「扩展并置为 1」与「取消」。
- 补零超过 1 MiB 改走危险确认框，写明扩展后的大小：`SETBIT` 一次分配、执行期间阻塞服务端，
  `SETBIT k 4294967295 1` 就是 512 MB。
- 扩展不能撤销：反向 `SETBIT` 只清位，值不会变短。这次写入的 toast 不带「撤销」，写明「扩展不能撤销」。
- offset 超过 `SETBIT` 的上限 2³² − 1 直接报错。前后端都校验。

扩展的判断只在前端：后端无法原子地「先比长度再写」，而这道关防的是人的手误，不是并发。

### 写后刷新

写成功后发 `changedInPlace`：KeyTab 转正标签页、刷新元信息（大小会变），但不重挂视图——窗口位置、
选中位、每行宽度都是用户正在看的东西。扩展后若窗口数变了，窗口条随之更新。

## 后端

四个命令，都是单 key，集群下不涉及 `PipelineTarget` 的分组与 CROSSSLOT：

| 命令 | 形状 | 说明 |
|---|---|---|
| `redis_get_string_range` | `(connectionId, key, offset, length) → StringRange { strlen, data: RedisText }` | `STRLEN` + `GETRANGE offset offset+length-1` 一个 pipeline，`PipelineTarget::Key`。`length` 上限 64 KiB。`data` 不截断（`text_from_bytes`），总长另放 `strlen`：这里的窗口是有意的局部，不是截断，`totalBytes` 不能挪用 |
| `redis_set_bit` | `(connectionId, key, offset, value) → u8` | 返回原值。`offset` 超过 2³² − 1 报 `InvalidCommand` |
| `redis_bitpos` | `(connectionId, key, bit, startByte) → BitposResult { position?, scannedToByte }` | 见「查找下一个 0 / 1」：1 MiB 一块，每次最多 16 MiB，`end` 显式 |
| `redis_bitcount` | `(connectionId, key) → u64` | 只接受 `STRLEN` 不超过 1 MiB 的值，更大的报错并提示走任务 |

加上任务 `redis_start_bitcount`（见「全量计数」）。

- 窗口取值复用 `string_window_probe` 的写法，把起点参数化；`GETRANGE` 是闭区间，末下标单测要能看见。
- 所有形状进 `models.rs` 与 `src/types/ipc.ts`，前端入口在 `src/api/redis.ts`。

## 能力

**不登记。** 用到的都是老形态：`GETRANGE`、`SETBIT`、按字节范围的 `BITCOUNT`（2.6）、`BITPOS`（2.8.7）。
刻意不用 7.0 的 `BIT` 单位——字节单位加前端按位查已经够用，用了反而要登记能力、要在老版本上降级。

## 落地去向

| 内容 | 去向 |
|---|---|
| 模式切换、网格、措辞、视觉、窗口、查找、计数、翻转、扩展、写后刷新 | 新建 `doc/frontend/bitmap-mode.md`；视觉稿沿用 [fe_ref/08-bitmap.html](../fe_ref/08-bitmap.html)，同 [hll-viewer](../frontend/hll-viewer.md) 引用 07 的做法。[README](../README.md)「代码路径 → 文档」登记 `BitmapView.vue` 与 `StringViewer.vue`（位图模式） |
| 四个命令与 `StringRange` 的形状、窗口不是截断 | [ipc-contract](../backend/ipc-contract.md) 新增一节 |
| `bitcount` 任务的进度口径与结果事件 | [tasks](../backend/tasks.md)「进度口径」 |
| 格子尺寸、两档行高的令牌 | `tokens.css`；[visual-language](../frontend/visual-language.md) 只写用途 |
| HLL 先于 StringViewer 分发是承重的 | [hll-viewer](../frontend/hll-viewer.md)「首先是防损坏」补一句 |
| 需求条目 | [backlog](../backlog.md)「Bitmap」删除，「不做」部分移入 `bitmap-mode.md` 的「不做」；[roadmap](../roadmap.md) 移除本项；`CHANGELOG.md` 的 `Unreleased` 记一句 |

## 验证

- 单元测试：`offset` 上限校验；窗口 pipeline 的 `GETRANGE` 末下标；`BITPOS` 分块的 `start` / `end` 序列与 16 MiB 上限；
  `BITCOUNT` 分块边界。
- e2e（`#[ignore]`）：
  - 位序：`SETBIT k 0 1` 后 `GETRANGE` 回 `0x80`；
  - `SETBIT` 返回原值；写后 TTL 不变；
  - 越界 `SETBIT` 把 `STRLEN` 扩展到 `offset / 8 + 1`；
  - 全 1 的值找 0：显式 `end` 时为 `-1`；跨 1 MiB 块边界的命中位置正确；
  - `BITCOUNT` 分块之和等于整值 `BITCOUNT`；
  - 只读会话下 `redis_set_bit` 被拒，读命令照常；
  - 集群下四个命令都落在 key 所在节点（看 `rejected_calls`）。
- vitest：offset ↔ 字节 / 下标 / 掩码换算；窗口内本地查找；扩展量与 1 MiB 阈值的判定；每行宽度的默认档。

## 不做

- **自动识别 bitmap**：没有魔数，见「入口与模式切换」。
- **单击即翻转**：见「翻转」。
- **网格画出值之外的位**，或任何让误点扩展值的入口：见「扩展」。
- **撤销扩展**：Redis 没有把 STRING 截短的命令，只能整值重写，那会碰 TTL 与并发写。
- **`BIT` 单位（7.0）**：见「能力」。
- **多 key `BITOP`**：必须写目标 key，集群下要求同槽位（CROSSSLOT），大 key 阻塞主线程。
- **`BITFIELD` 位域读写**：布局不在数据里，每次都要用户声明，用的人少。
- **位图模式按 key 或模式记住**：需要一套「这类 key 默认怎么看」的设置，与 [backlog](../backlog.md)
  「msgpack 与 protobuf 只能一个一个手点」的连接级默认是同一个问题，到时一起设计。

# 提案：非 UTF-8 的 key 名

对应 [backlog](../backlog.md)「非 UTF-8 的 key 名扫不出来」。实现后设计部分并入
[backend/ipc-contract](../backend/ipc-contract.md)、[backend/tasks](../backend/tasks.md)、
[frontend/key-tree](../frontend/key-tree.md)、[frontend/tabs](../frontend/tabs.md)，本文删除。

## 现状

Redis 的 key 是任意字节，IPC 上却是 `String`。[backend/ipc-contract](../backend/ipc-contract.md)「写入参数是字节」
把它写成了一个例外：值、hash 字段名、消费组名都走字节，唯独 key 名只支持 UTF-8。

- **侧栏整页失败。** `connection::parse_scan_response` 遇到一个非 UTF-8 的 key 就让整页报错，同一页里的
  其他 key 也看不到。搜索任务同理。
- **批量任务也失败。** 任务的扫描（`task::scan_one_page_with_nodes`、`scan_cluster_one_page`）用的是同一个函数，
  所以按模式批量删除、批量改 TTL、按模式导出、内存分析，只要扫到一个二进制 key，整个任务就失败。偏偏清理一批脏 key 正是最需要这些任务的时候。
- **形状已经有三种。** 单 key 参数是 `key: String`（53 个命令）；批量删除、批量 TTL、导出的显式列表是
  `RedisCommandArg { string | binary }`，但批量删除与批量 TTL 在 `redis_arg_to_string` 里拒收 `binary`，
  只有导出真的按字节用；消费组名是读侧 `RedisText`、写侧 `groupBase64`。
- **底层已经是字节。** `PipelineTarget::Key(&[u8])`、`dump_key_chunk<K: AsRef<[u8]>>` 收字节；集群槽位
  由服务端 `CLUSTER KEYSLOT` 算，也没有 UTF-8 假设。卡住的只是 IPC 与前端。

## 形状：沿用「名字是字节」那一条

key 名与消费组名是同一类东西——要原样发回服务端的标识符，所以照搬已有的规矩，不另立一种形状：

| 方向 | 形状 | 先例 |
|---|---|---|
| 读侧（`KeyEntry.key`、`KeyMeta.key`、任务事件里的 key） | `RedisText`，`totalBytes` 恒为空 | `StreamGroup.name` |
| 单 key 参数 | `keyBase64: string`；改名的新名字 `newKeyBase64` | `groupBase64` |
| 列表参数 | `keysBase64: string[]`，取代任务选项里的 `RedisCommandArg[]` | `membersBase64` |
| 模式参数（`pattern`、`patterns`） | 不变，仍是文本 | — |

实现之后，「写入参数是字节」里的「key 名例外」一段删掉，规则变成没有例外。

**不选非标签联合 `string | { base64 }`。** 它的好处是 UTF-8 的 key 在 IPC 上一个字节都不变，改动面小。但它是第四种
形状，读 IPC 契约的人要多记一条只适用于 key 的规矩；而且模板字符串 `` `${key}` `` 遇到对象不报错，只会悄悄
变成 `[object Object]`。参数一律 base64 则把「拿显示文本去发命令」这类错误挡在类型上：参数名就叫 `keyBase64`，
传一个显示用的字符串过去，名字本身就在提醒。

**代价是 IPC 变大一点。** 一个 `KeyEntry` 的 key 从 `"user:1"` 变成 `{"text":"user:1","base64":null,"totalBytes":null}`，
一页 1000 个 key 多出约 40 KB JSON。扫描是分页的，可以接受。给 `RedisText` 的空字段加 `skip_serializing_if`
能省掉这部分，但前端有 `=== null` 的判断会因为拿到 `undefined` 而漂移，不为它冒这个险。

## 后端

- `parse_scan_response` 返回 `Vec<Vec<u8>>`，删掉 UTF-8 检查；`annotate_keys`、`chunk_keys` 及其调用方随之改成字节。
- 命令边界统一解码：`fn decode_key(base64: &str) -> AppResult<Vec<u8>>`，非法 base64 报 `redis.invalid_key`，
  什么都不发。服务层函数收 `&[u8]`，redis-rs 的 `.arg(&[u8])` 照常可用；`ValueRef` 各变体里的 `key` 一并改。
- 回给前端的 key 一律 `textFromBytes` 同款构造出 `RedisText`：`KeyEntry`、`KeyMeta`、
  `TaskEventItem::Key` / `Memory`、克隆快照。
- 错误文案与日志里出现 key 时用有损显示（`String::from_utf8_lossy`），只用来给人看，不用来发命令。
- 批量删除、批量 TTL 不再拒收二进制 key：`redis_arg_to_string` 删除，三处任务选项统一为 `keysBase64`。
  `RedisCommandArg` 之后只剩 `events::summarize_args` 一个用处，到时一起看要不要留。

## 前端

### 身份：`keyId`

前端拿 key 做身份的地方很多：标签页去重（`tabs.ts` 的 `findKeyTab`）、树的 `KeyNode.path` 与展开/选中集合、
会话 store 里的 key 列表、搜索结果、失效标灰。消费组那边的先例是 `base64Of(name)`，但 Key 树要对十万级的 key
建树（[architecture](../architecture.md)「性能敏感区」），每个文本 key 都过一遍 `TextEncoder` 加 base64 不划算。
所以 key 的身份另用一个便宜的单射：

```ts
// src/lib/redisKey.ts
keyId(key: RedisText): string
//   文本、且不以 \0 开头   → 原文（绝大多数 key，零开销）
//   文本、以 \0 开头       → '\0t' + 原文
//   二进制                 → '\0b' + base64
```

以 `\0` 开头的身份只可能是 `\0t…` 或 `\0b…`，其余身份都是原文，所以不会撞车。树里文件夹的 `path` 也走同一个
转义，免得一个以 `\0b` 开头的文本文件夹撞上二进制 key。发命令时用 `base64Of(key)`，不用 `keyId`。

### 显示：`keyLabel`

- 合法 UTF-8 的片段原样显示，非法字节与控制字符写成 `\xNN`；`\` 本身写成 `\\`，免得与转义混淆。
  不照搬 redis-cli 把所有非 ASCII 都转义的写法：`订单:\xff` 比 `\xe8\xae\xa2\xe5\x8d\x95:\xff` 好认。
- 二进制 key 在名字后面带一个「二进制」小标，用次要文字色，不用红色（这不是危险）。
- key 名是数据，等宽字体照旧（[visual-language](../frontend/visual-language.md)）。
- 标签页标题、元信息头、删除确认框里的 key 名一律 `keyLabel`。

### Key 树：文件夹永远是文本

二进制 key 同样按分隔符的字节切段，但**一旦某段不是合法 UTF-8，从这一段起剩下的部分整体成为一片叶子**。
`user:\xff\xfe:1` 落在 `user` 文件夹下，叶子名是 `\xff\xfe:1`；前缀本身就是二进制的 key 落在根上。

这样文件夹前缀永远是文本：「从前缀拼 MATCH 模式」与 `escapeGlob`（[key-tree](../frontend/key-tree.md)「前缀生成模式必须转义
glob 元字符」）、文件夹内搜索、前缀权威这些逻辑一行都不用改。代价只是极少数二进制前缀的 key 不折叠。

### 操作

- **能做的**：打开、查看与编辑值、改 TTL、删除、批量删除与批量 TTL、导出、克隆到一个文本名、改名成文本名。
- **克隆与改名的目标名**是文本输入框。源是二进制 key 时**不预填**：预填 `keyLabel` 会把 `\xff` 当成四个字面字符写进去。
- **复制 key 名**：复制 `keyLabel`，二进制 key 的菜单里多一项「复制为 base64」，因为转义写法贴到别处不能还原字节。
- **精确命中**（[key-tree](../frontend/key-tree.md)「精确命中」）比的是输入框文本与 `key.text`，二进制 key 不会被精确命中。这是对的：没人能把它敲出来。

## 分三段交付

在同一个功能分支上，各段通过验证后单独提交。

| 段 | 内容 | 用户可见 |
|---|---|---|
| 1. 后端按字节扫 | `parse_scan_response` 返回字节，批量删除、批量 TTL、按模式导出全程按字节；侧栏扫描、搜索与内存分析要把 key 交给前端，暂时**跳过**非 UTF-8 的 key，而不是整页失败 | 批量任务不再因二进制 key 失败；侧栏不再整页报错 |
| 2. 参数改字节 | 53 个命令的 `key` 改为 `keyBase64`、任务选项改为 `keysBase64`；前端仍持有文本 key，调用处 `base64FromText(key)` | 无，纯机械改动，e2e 验证行为不变 |
| 3. 读侧改 `RedisText` | `KeyEntry.key` 等改为 `RedisText`；前端 `keyId` / `keyLabel`、树的切段规则、标签页、操作限制 | 二进制 key 出现在侧栏，可以打开和操作 |

第 2 段和第 3 段分开，是因为第 2 段不改变行为：先单独把参数形状换掉，跑一遍全量 e2e 证明没有回退，第 3 段的
diff 就只剩语义变化。第 1 段的「跳过」只是过渡：第 3 段让二进制 key 显示出来，过渡也就结束了。

## 测试

- **Rust 单元**：`parse_scan_response` 收非 UTF-8 的 key；`decode_key` 对非法 base64 报错。
- **vitest**：`keyId` 的单射（以 `\0`、`\0t`、`\0b` 开头的文本 key 与二进制 key 互不相撞）；`keyLabel` 的转义；
  树的切段规则（二进制段之后合成叶子、文件夹 path 走转义）。
- **e2e**：单机准备 `\xff\xfe:bin`、`user:\xff`、`\x00lead` 三个 key，集群再准备一个带 hashtag 的
  `{\xff}x`，用来确认槽位按字节计算。覆盖：扫描与搜索能看到；元信息、取值、写值、改 TTL、改名成文本、删除；
  按模式批量删除与批量 TTL 能处理到它们；内存分析列得出它们；导出再导入后字节不变。改的是 `services/values.rs` 与连接层，
  每段都跑全量 `./scripts/dev/e2e.ps1`。

## 不做

- **新建二进制 key、改名成二进制名。** 这要一套转义输入语法，而这套语法会改变含 `\` 的文本 key 的含义
  （`a\x41` 是四个字符还是两个？），得单独设计。真有需要可以先从 CLI 做。
- **CLI 里输入二进制 key。** `cli::parse_cli` 用的是 `shell_words`，不认 redis-cli 的 `"\xff"` 写法；
  要支持就得改 CLI 的引号规则，与本提案无关。
- **二进制文件夹。** 见「Key 树：文件夹永远是文本」。要支持，模式参数也得改成字节，牵涉面翻倍，收益只是
  极少数 key 能多折叠一层。
- **Monitor 与订阅里的二进制参数。** 它们走 `open_dedicated_client` 的另一条路径，不在本提案范围内。

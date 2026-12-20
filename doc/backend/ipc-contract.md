# IPC 契约

覆盖：`src-tauri/src/commands/`、`src-tauri/src/services/values.rs` 与 `values/`、`src-tauri/src/services/redis_values.rs`、`src-tauri/src/services/key_type.rs`、`src-tauri/src/services/connection.rs`（`annotate_keys` 与 `get_key_meta` 的类型归一、`read_json_meta`）、`src-tauri/src/models.rs`、`src-tauri/src/error.rs`（`AppErrorPayload`、`CodedError`、`InvalidKey`）、`src-tauri/src/error_codes.rs`、`src-tauri/tests/redis_binary_keys.rs`（单 key 命令、元信息的槽位）、`src-tauri/tests/redis_stream_write.rs`、`src-tauri/tests/redis_stream_groups.rs`、`src-tauri/tests/redis_hash_field_ttl.rs`、`src-tauri/tests/redis_bitmap.rs`、`src-tauri/tests/redis_json.rs`、`src/api/`、`src/types/ipc.ts`、`src/lib/redisText.ts`、`src/lib/keyTypes.ts`（类型 id 的识别）

前端与 Rust 之间的边界是一组**按类型划分的语义化命令**：前端说「取这个 hash 的下一页」，
不说「发一条 `HSCAN`」。边界画在这里，是因为反过来的形状——前端拼命令、后端透传——
会把 Redis 协议知识全部泄漏进 Vue 组件：RESP2 / RESP3 的形状差异只能在组件里嗅探
（`ZRANGE … WITHSCORES` 回的是扁平数组还是成对数组，猜错就在半页处以为读完了），
三种分页语义被迫硬套成一种，逐条命令等于逐条 IPC，pipeline 无从谈起，
渲染进程里还得手搓并发队列，集群路由也只能交给 redis-rs 兜底。分层原则见
[architecture](../architecture.md)「前后端分层」，只读守卫见 [sessions](sessions.md)「只读属于会话」。

命令清单以 `src-tauri/src/commands/redis.rs` 的 `#[tauri::command]` 为准，前端封装在
`src/api/redis.ts`。TS 类型是 `src/types/ipc.ts` 手工维护的镜像，没有生成器——
改 `models.rs` 或 `services/values.rs`（含 `values/`）的形状就要同步改它。

## 一个用户动作一个命令

命令层只做「一个用户动作 = 一个命令」的映射：**不做业务编排、不缓存、不推断意图。**
写侧最容易滑向 ORM，这条线就是防这个的。

- `redis_set_key_ttl` 用一个 `mode`（`TtlMode`）收敛 `PERSIST` / `EXPIRE` / `EXPIREAT`
  是可以的：它们是同一个用户动作（编辑 TTL）的三种表达。Hash 字段的 `redis_set_hash_field_ttl`
  同理收敛 `HPERSIST` / `HEXPIRE` / `HEXPIREAT`，见「Hash 字段 TTL」。
- 「帮你算出该 `HSET` 哪些、该 `HDEL` 哪些」的 `save_hash(entries)` 不做：那是业务逻辑，属于前端。
- Hash 字段改名是一个用户动作，所以是一个命令 `redis_rename_hash_field`，不是前端先 `HDEL` 再 `HSET`：
  分两条发会丢掉字段 TTL，第二条失败还会丢字段。它与 `redis_set_hash_field` 都按能力选写法、保留字段的过期时间，
  见 [capabilities](capabilities.md)「Hash 保存」。
- 一个命令内部可以发多批 pipeline。`redis_get_key_meta` 要两批——`TYPE` 决定了下一批
  用哪个大小命令——但对前端仍是一次调用。
- 「可能没有」用 `Option` 表达，不让前端 try/catch。pipeline 开了 `ignore_errors`，
  被 ACL 或 `rename-command` 拒掉的那一格读成 `None`（`redis_values::optional_value`），
  所以 `KeyMeta.memory` 为空是正常情况而不是错误；`slot` 只有集群才有。
- **批量是任务，不是命令。** 长耗时、可取消、带进度的操作（批量删除、批量 TTL、导入导出、
  克隆、内存分析）走 `services/task.rs` 的 `redis_start_*`。往命令层塞一个「批量」，
  这条线就松了。

## 类型识别

`keyType`（`KeyEntry`、`KeyMeta`、任务事件项、克隆快照与 `KeyWriteResult`）是**类型 id**，不是 `TYPE` 的原文。
归一只在后端一处：`services/key_type.rs` 的 `normalize_key_type`（pipeline 里的一格用 `key_type_cell`，
顺带把 `none` 读成「key 已不在」）。内建类型的回复本身就是 id；模块类型换成登记过的稳定 id，
现在只有 `ReJSON-RL` → `json`（RedisJSON、valkey-json、Dragonfly 的 JSON 都回这个串）。

- **产出 `keyType` 的地方都经过它**：`connection::annotate_keys`（侧栏扫描，以及扫描任务的事件项，
  见 [tasks](tasks.md)「事件项带 keyType」）、`connection::get_key_meta`、克隆（`SNAPSHOT_SCRIPT` 回的是 `TYPE` 原文，
  `clone_task` 归一后才进快照与结果）。前端不认识 `ReJSON-RL` 这种串：一种类型两个名字，每个按类型分支的地方
  都要写两遍，漏一处就是一个灰点。
- **没登记的模块类型原样透传**，前端照旧显示「未知」与中性灰点（`src/lib/keyTypes.ts` 认不出的一律退回 `none`）。
  后端的 `MODULE_TYPES` 与前端的 `KEY_TYPES` 一起加；界面用不到的类型不预先登记，没人用的条目没人验证。
- 前端的 `KEY_TYPES` 只管识别与显示。新建 Key 能建哪几种以 `src/lib/keyCreation.ts` 的 `CREATE_TYPES` 为准，
  两张表各自增减。

### 元信息头

`get_key_meta` 的第二批按类型 id 选命令：

| 类型 | 大小 | `OBJECT ENCODING` |
|---|---|---|
| 内建类型 | `size_command`：`STRLEN` / `HLEN` / `LLEN` / `SCARD` / `ZCARD` / `XLEN` | 发 |
| `json` | `JSON.TYPE`、`JSON.OBJLEN`、`JSON.ARRLEN`、`JSON.STRLEN`，路径都是 `$`，按根的种类取一格 | 不发 |
| 没登记的模块类型 | 没有 | 不发 |

`MEMORY USAGE`、集群下的 `CLUSTER KEYSLOT` 对所有类型照发；对 JSON，`MEMORY USAGE` 会遍历整棵树（开销见 [json](json.md)「开销」），
每取一次元信息（`KeyTab` 的 `refreshMeta`）就付一次，JSON 查看器每次写成功之后也会取（`changedInPlace`）。树的读取不发它。

- **模块类型不发 `OBJECT ENCODING`。** 它们一律回 `raw`，元信息头写一个「编码 raw」没有意义。
  判据是「不是内建类型」（`key_type::is_builtin_type`），登记与否都一样，`encoding` 为空。
- **JSON 的大小取决于根的种类**，一条命令管不了：四条一起发，类型不符的那几条回 `[nil]`，不报错。
  对象取字段数、数组取项数、字符串取 `STRLEN` 的 UTF-8 字节数，数字、布尔、`null` 没有大小。
  **只读与根的种类对应的那一格**（`connection::read_json_meta`）：pipeline 不是事务，两条命令之间根被换成别的种类时，
  对应那一格是 `[nil]`，大小如实为空，不冒用另一种长度。
- **根的种类进 `KeyMeta.json.root`**（`models::JsonKind`：`object` / `array` / `string` / `number` / `boolean` / `null`）。
  `JSON.TYPE` 的 `integer` 归并成 `number`，界面不区分两者：Dragonfly 把超出 i64 的整数报成 string，
  valkey-json 把 u64 的最大值报成 number，`JSON.TYPE` 只拿来分容器与标量。`JSON.TYPE` 那一格拿不到（ACL、改名）时
  `json` 与 `size` 都为空，`keyType` 仍是 `json`。
- **`KeyMeta.json` 还带打开时的默认视图（`defaultView`：`text` / `tree`）与根节点的文本预检（`text`：`JsonTextBudget`）**，
  都用同一批里已经取到的 `MEMORY USAGE` 算（`models::JsonMeta::new`），不多发命令：内存拿得到且不超过 `DEFAULT_VALUE_LIMIT`
  才默认用文本，拿不到就用树；内存超过 `FULL_VALUE_LIMIT` 时 `text.blocked`。口径见 [json](json.md)「文本」。
- **`$` 形式的回复按「恰好一个匹配」读**：`redis_values::single_path_match` 剥掉单元素数组，
  `JsonKind::from_type_reply` 在它之上认类型词。实测形状：RESP2 下四家都是 `[x]`；RESP3 下 RedisJSON 与 Dragonfly 的
  `JSON.TYPE` 多包一层（`[[x]]`），valkey-json 不包；类型词在 valkey-json 上是 simple string，别家是 bulk string。
  key 在两批之间消失时各家不同（RedisJSON 三条长度命令都报错，Dragonfly 的 `OBJLEN` / `STRLEN` 报错而 `ARRLEN` 回 nil，
  valkey-json 都回 nil，`JSON.TYPE` 四家都回 nil），一律读成空。
  会话固定 RESP2（CLI 拦 `HELLO 3`，见 [sessions](sessions.md)「CLI 不能改会话的连接状态」），两种协议的形状都接住，
  协议哪天变了也不会静默读空。

e2e：`tests/redis_json.rs`，Redis 8、Redis Stack 7.2、valkey-bundle、Dragonfly 四家各跑一遍：侧栏扫描、扫描任务的页循环、
元信息头、克隆都给出 `json`；对象、数组、字符串、整数、浮点、布尔、`null` 根的 `json.root` 与 `size`；`encoding` 为空，
`MEMORY USAGE` 与 TTL 照常；只读会话的 CLI 放行 JSON 读命令、拦下写命令。

## 参数形状按分页语义

参数按**每种类型真实的分页语义**设计，不做统一抽象：

| 类型 | 分页 | 语义 |
|---|---|---|
| Hash / Set | 游标 + MATCH + COUNT | 无序、可能重复；`COUNT` 是提示不是配额，一页回 0 条不代表结束 |
| List / ZSet | 下标区间（ZSet 另有 `rev`） | 有序、精确；后端带回 `total`，边界是算出来的 |
| Stream | ID 区间 + COUNT + `rev` | 开闭语义特殊，`XREVRANGE` 的端点反序由后端处理；`(id` 开区间是 6.2 语法，后端换成相邻 ID 再发 |

顺序是 List 与 ZSet 的语义——插入顺序、分数序——SCAN 家族给不了，所以它们的主视图
只能按下标分页，也因此没有成员搜索。

## 写入参数是字节

写入命令的值参数一律是 base64 字节（`value_base64`、`field_base64`、`members_base64` 等）：
Redis 的值是任意字节，JSON 字符串装不下非 UTF-8。hash 字段名同理——拿界面上显示的
十六进制去 `HSET` / `HDEL`，写进去的是一个名叫 `1f 8b 08` 的新字段。
Stream 的消费组名、消费者名也同理：读侧是 `RedisText`，发回服务端时是 `groupBase64` / `consumerBase64`，
见「Stream 消费组读取」。

key 名也是同一类东西——要原样发回服务端的标识符，所以照搬同一条规矩，没有例外：

| 方向 | 形状 |
|---|---|
| 读侧（`KeyEntry.key`、`KeyMeta.key`、任务事件 `key` / `memory` 的 key、克隆快照的源与目标） | `RedisText`，`totalBytes` 恒为空 |
| 单 key 参数 | `keyBase64`；改名的新名字 `newKeyBase64`，克隆是 `sourceKeyBase64` / `targetKeyBase64`；`ValueRef` 各变体里也是 `keyBase64` |
| 列表参数 | `keysBase64`（`redis_delete_keys`，批量删除、批量 TTL、导出的任务选项） |
| 模式参数（`pattern`、`patterns`） | 不在此列，仍是文本 |

- 命令边界统一用 `redis_values::decode_key` 解码，非法 base64 报 `redis.invalid_key`、什么都不发；
  服务层只见字节。
- 扫描按字节读（`connection::parse_scan_response`），没有 UTF-8 检查：一个二进制 key 不能让同一页的其他 key
  跟着消失，批量任务也不能因为扫到它就失败。
- 回给前端的 key 一律 `text_from_bytes` 构造。错误文案与日志里出现 key 时只做有损显示，不拿它发命令。
- 前端拿 key 做身份、做显示的规则在 `src/lib/redisKey.ts`，见 [frontend/key-tree](../frontend/key-tree.md)「二进制 key」。

参数一律 base64 而不是 `string | { base64 }` 的非标签联合：后者让 UTF-8 的 key 在 IPC 上一个字节都不变，
但值、字段名、消费组名都已经是「读侧 `RedisText`、参数 base64」，key 另用一种形状，读契约的人就要多记一条只适用于 key 的规矩；模板字符串 `` `${key}` `` 遇到对象也不报错，
只会悄悄变成 `[object Object]`。参数名就叫 `keyBase64`，把一个显示用的字符串传过去时名字本身就在提醒。

代价是 IPC 变大一点：一个 `KeyEntry` 的 key 从 `"user:1"` 变成 `{"text":"user:1","base64":null,"totalBytes":null}`，
一页 1000 个 key 多出约 40 KB JSON。扫描是分页的，可以接受。

## RedisText

取值命令返回的值一律是 `RedisText`（`models.rs`）：

- **`text` 与 `base64` 恰好有一个非空。** 字节是合法 UTF-8 时只给 `text`，否则只给 `base64`。
  UTF-8 无损可逆，前端用 `TextEncoder` 就能还原字节，不必每个值都多传一份 base64——
  一个 200 字段的普通 hash 全传两份纯属浪费。
- 消费方一律 `text ?? base64`：分支落在展示层（要文本还是要十六进制），而不是落在结构上。
  读取工具在 `src/lib/redisText.ts`。
- 非 UTF-8 不是边缘情况：gzip 的魔数是 `1f 8b`，**所有压缩值都走 `base64`**。

旧形状 `RedisValue`（UTF-8 转 `String`、否则转 `Object { type: "binary" }`，同一个字段两种形状）
只剩 CLI 的 `CommandResult` 在用，功能路径不再出现。

## 截断契约

`total_bytes` 非空即表示被截断，值是原始总字节数。

- 界面必须如实写出「显示前 N / 共 M」，不能默默给一个看起来完整的值。
- **截断过的值一律禁止保存。** 把截断后的内容写回去会静默丢掉后面的部分，这是最难发现、
  也最不可逆的一类数据损坏。编辑入口在 `total_bytes` 非空时必须转只读：`StringViewer`
  禁用保存；集合类的文本编辑框统一由 `lib/redisText.ts` 的 `textEditBlockedReason` 判断
  （截断或非 UTF-8 都禁用，后者在编辑框里是十六进制），Hash 与 List 共用它。
- **截断的 Set / ZSet 成员不能写也不能删。** 成员本身就是定位符，`ZADD` / `SREM` / `ZREM`
  都要完整字节；拿截断后的字节去发，`ZADD` 会新增一个成员，删除会删到恰好等于那段前缀的
  另一个成员。由 `memberLocateBlockedReason` 判断，界面禁用按钮并写明原因。
  非 UTF-8 但完整的 ZSet 成员只允许改分数，成员按原始字节写回。
- 截断由后端做，截的是原始字节。上限以 `redis_values::DEFAULT_VALUE_LIMIT`（STRING）、
  `values::MEMBER_VALUE_LIMIT`（集合成员）为准；成员的上限小得多，因为一页有几百条。

**STRING 的截断在服务端完成**（`values::windowed_string_value`）：`STRLEN` + `GETRANGE 0 (limit-1)`
一个 pipeline，一次往返拿到真实总长与窗口。整值 `GET` 会让服务端把值全量复制进这条连接的
输出缓冲区（512 MiB 的 key 就是瞬时多出 512 MiB 与一次可感知的停顿），再全量搬回来只为
本地截出一个窗口，传输还会顶穿响应超时。

pipeline 不是事务，两条命令之间值可能被并发写大。窗口取满而 `STRLEN` 对不上时一律按截断处理
（`redis_values::text_from_window`）——否则编辑器会放开一个其实被截断的值。

成员值（hash value、list item、set / zset member）没有范围读命令，只能取回后在后端截。

截断点可能落在多字节字符中间，这时退到最后一个完整字符（`redis_values::decode_utf8`）——
否则一段纯中文会因为切在汉字腰上而整个退化成 base64。

## 完整值重取

`redis_get_full_value` 按定位符（`values::ValueRef`）把分页里被截断的那份值重取回来，
上限以 `values::FULL_VALUE_LIMIT` 为准。它存在的理由是解码：半截 gzip 跟半截 msgpack 一样解不开，
想解码就得先有完整字节（见 [frontend/codecs](../frontend/codecs.md)「截断守卫」）；而成员值的分页上限
很容易撞到——一个 Spring 的 Java 对象、一份 PHP session、一条 msgpack 缓存都可能超。

- 它是「一个用户动作 = 一个命令」：用户在 `ValueDrawer` 的截断横幅里点「加载完整值」。
  **必须显式触发**，不是把分页上限放大——一页 200 条各取完整值，每次打开 key 都是灾难。
  点 codec 不会触发重取：截断的值上 codec 菜单直接置灰，下一步由横幅给出。
- 返回形状恒定是 `RedisText`，`ValueRef` 是同一个语义（按定位符取单个值）的几种定位形态，
  是真正的 sum type，不是下面「不做」里 `get_key_detail` 的复活——那个撑不住是因为它把三种
  不同的分页语义塞进一个签名，参数互斥、返回形状随类型变。
- `FULL_VALUE_LIMIT` 比 `codec::MAX_CODEC_PAYLOAD_BYTES` 小：值要 base64 过 IPC，膨胀三分之一，
  解码上限那么大的值过 IPC 会卡。
- 截断契约不变：重取后 `total_bytes` 为空才允许保存，仍然超限就仍然只读。

各类型能不能重取，取决于它有没有一个**不截断的定位符**：

| 类型 | 定位符 | 重取 |
|---|---|---|
| String | key | 走与 `redis_get_string_value` 同一条窗口路径，只是上限更大 |
| Hash | key + field | `HGET`。field 名在分页里不截断（`values::short_text`），按原始字节发 |
| List | key + 下标 | `LINDEX` |
| Stream | key + entry ID + entry 内字段下标，附字段名 | `XRANGE key <id> <id> COUNT 1` 后取第 `index` 对，见下文 |
| JSON 字符串节点 | key + 路径段（`json`：`{ keyBase64, path }`，段同 `json::JsonSegment`） | 先 `JSON.TYPE` 确认还是字符串，再 `JSON.GET` 取回后截断；目标已不是字符串报 `redis.json_node_changed`，不回空值。见 [json](json.md)「大字符串」 |
| Set / ZSet | 成员本身就是值 | **不能** |

Stream 字段（`streamField`）的三条规矩，都在 `values::stream_field_value`：

- **按下标定位，不按字段名。** 一条 entry 里字段允许重名（`XADD k * a 1 a 2` 合法，新建 key 时也不去重），
  按名字定位取到的是第一个同名字段。entry 写入后不可改，字段位置是稳定的。
- **字段名只用来校验**，按原始字节比较：该位置的字段名对不上就报错（`redis.stream_field_mismatch`；这个位置上已经没有字段是
  `redis.stream_field_missing`），不返回别的字段的值。ID 不会被复用，
  但 key 被删掉再用显式 ID 重建（测试数据常见）后，同一个 `id + index` 会指向另一条内容。
- **条目不存在时报错，不回空值。** `hashField` 取到 nil 回空值，这条路在这里不成立：空值在抽屉里看起来
  就是「这个字段是空串」，而条目其实已被 `XDEL` / `XTRIM` 删掉了。

ID 只收完整的 `<ms>-<seq>`：`-` / `+` 这类区间端点会取到别的条目。`XRANGE` 是 entry 粒度的，整条搬回来再取一格，
所以 `FULL_VALUE_LIMIT` 对 Stream 只保护 IPC、不保护网络——重取仍然必须显式触发。

**Set / ZSet 重取不了，这是 Redis 的数据模型。** 成员既是值又是定位符：要精确定位它得先有完整成员，
而正是因为它被截断了才要重取。所以没有对应的 `ValueRef` 变体，`SetViewer` / `ZSetViewer` 不给抽屉传
定位符，而是传 `noTargetReason`，横幅上照实写出原因，而不是把按钮一禁了事。谁想「补齐」这一格，
先看这一段。

调用方是 `ValueDrawer`：`HashViewer` 传 `hashField`，`ListViewer` 传 `listIndex`，`StreamViewer` 传
`streamField`（字段级选中见 [frontend/stream-viewer](../frontend/stream-viewer.md)「字段级选中」），`JsonTreeView` 传 `json`。
另一处是 JSON 修改值的对话框（`useJsonWriteForm`）：要改的字符串没随窗口取回时，打开对话框就按 `json` 取完整值来预填，
打开对话框本身就是显式请求（[frontend/json-viewer](../frontend/json-viewer.md)「写」）。`string` 变体后端
可用，但目前没有前端调用方（`StringViewer` 的截断横幅不提供重取），见 [backlog](../backlog.md)
「截断的 STRING 解不了码」。

## 错误

`AppError` 序列化后就是 `AppErrorPayload`，Tauri 把它作为 reject 值抛给前端，`src/api/invoke.ts` 包成 `AppFault`。
**后端不生成给人看的句子**：它给 code 与参数，句子在前端词典里（`src/i18n/*/errors.ts`），见
[frontend/i18n](../frontend/i18n.md)。

| 字段 | 含义 |
|---|---|
| `code` | 稳定标识，前端按它取句子、按它分支 |
| `message` | 英文兜底：前端认不出这个 code 时才显示（`frontend.unexpected` 之类前端自己造的错误也走这条），日志里也用它 |
| `args` | 填进句子的命名参数，值是字符串或整数，键是 camelCase |
| `detail` | 外部原文，不翻译 |
| `cause` | 引起这个错误的错误（Stream 中途失败的那一块、挡住写法的能力），同样是 `AppErrorPayload` |
| `recoverable` | 恒为 `true` |

- **code 收在一处**：`error_codes.rs` 的 `ErrorCode`，每个 code 带一句英文兜底（`fallback`）。`ipc.ts` 的
  `ErrorArgsByCode` 手工镜像这张表并登记每个 code 的 args 形状（`ErrorCode` 是它的键）；中英词典的 `errors`
  按它约束，少一条、参数对不上 vue-tsc 都报错。Rust 测试 `every_code_is_mirrored_in_ipc_ts` 检查每个 code
  都登记过。新增 code 是三处一起改：`error_codes.rs`、`ipc.ts`、两份词典。
- **已有的 code 不改名。** 前端按其中一些分支（`redis.key_exists`、`redis.stream_*` 与 `_partial` 后缀、
  `redis.capability_unsupported`、`redis.readonly_write_rejected`、`redis.connection_not_found`、`connection_store.secret_unavailable`、
  `connection_store.secret_missing`、`config.ssh_auth_required`；JSON 查看器的
  `redis.json_key_changed`、`redis.json_path_missing`、`redis.json_node_changed`、`redis.json_path_unaddressable`、
  `redis.json_path_exists`、`redis.json_invalid`、`redis.json_keys_too_large`、`redis.json_text_too_large`），
  改名不会编译出错，只会悄悄走错分支。
- **`detail` 只放外部原文**：服务端回复、redis-rs、ssh、rustls、文件系统的错误。我们自己判出、用户能触发的原因
  （配置校验、地址解析、导入行格式、TTL 校验）各自是一个 code 加 `args`，不写进 `detail`。前端自己的 bug 才会触发的
  内部校验（「批量删除没有 key 也没有模式」之类）仍是通用 code（`redis.task_invalid_request`、`redis.invalid_command`）
  加英文的开发者说明。
- **`cause` 不拼进 `detail`**：中途失败的原错误、挡住写法的能力错误整个嵌进来，`AppFault` 把它按同样的规则渲染成
  一句话放进 `detail`。一个错误里两种来源的 `detail` 不会同时出现。
- 构造 Rust 侧的这类错误用 `AppError::coded(ErrorCode::X).arg(…).detail(…)`；有专门变体的（`PermissionDenied`、
  `CapabilityUnsupported`、`CliCommandRejected`）在 `payload()` 里平铺成 `args`。
- `AppFault.message` 与 `text`（句子 + `common.withDetail` + `detail`）**在构造时**按当前语言定型：已经弹出的错误、
  记在状态里的错误保持产生时的语言。

### 其余给人看的字段

同一条规矩：后端给结构，前端出句子。几个快照上还留着 `message` 字段，线上是英文兜底，`src/api/` 交给调用方之前
换成当前语言的句子（`api/notices.ts`），调用方读到的就是要显示的那句话：

| 字段 | 结构 | 换句子的地方 |
|---|---|---|
| `TaskStatusSnapshot` / `TaskProgressEvent` 的 `message` | `notice`（`TaskNotice`），见 [tasks](tasks.md)「完成摘要与失败原因」 | `getTaskStatus`、`cancelTask`、`setTaskPaused`、`onTaskProgress` |
| `CloneTaskSnapshot.message` | `phase`、`bytes`、`error`，见 [key-write](key-write.md)「克隆的阶段」 | `getCloneTask`、`onTaskProgress` 里的克隆条目 |
| `UpdateCheckResult.message` | `status` 与 `failure`（`missingVersion` / `invalidVersion`） | `checkUpdate`；标题已经说清时为 null |

`ConnectionStatusEvent` 在 `failed` 时带 `error`（打开连接的那个 `AppErrorPayload`），前端照错误处理。

## Hash 字段 TTL

Redis 7.4 / Valkey 9 起 Hash 字段可以各有过期时间。下面三件事都只在能力 `hashFieldTtl` 可用时开放
（判据与 Dragonfly 为什么不算，见 [capabilities](capabilities.md)「Hash 保存」）；实现在 `values/hash.rs` 的
HASH 字段 TTL 段，e2e 是 `tests/redis_hash_field_ttl.rs`。

### 分页带 TTL

`redis_get_hash_entries` 在 `hashFieldTtl.usable` 且这一页非空时，`HSCAN` 之后紧接着发一条
`HTTL key FIELDS n f…`，逐字段填 `HashEntry.ttl`：剩余秒数，-1 不过期，-2 是两条命令之间字段已经消失
（过期或被删）。字段按 `HSCAN` 拿到的原始字节发，不是展示用的 `RedisText`。

- **成本口径：每页多一条命令、一次往返，与页大小无关**（`HTTL` 一条带整页的字段）。key 树的 `withTtl`
  是每个 key 一条 `TTL`，一页几百条，所以做成默认关闭的开关（[frontend/key-tree](../frontend/key-tree.md)）；
  这里一页只多一条，又是 TTL 列唯一的来源，不设开关。
- **取不到不让整页失败。** 服务端不认（`guard` 照常降级并推送）、ACL 禁了 `HTTL`、回复长度或形状对不上，
  这一页的 `ttl` 全部为空——全有或全无，对不上号的 TTL 比没有 TTL 更糟。权限被拒不降级：权限不是能力。
- `ttl` 为空不序列化（`skip_serializing_if`），前端读到的是缺省。Stream 条目的字段对复用 `HashEntry`，永远没有它。

### 设置与移除

`redis_set_hash_field_ttl(fieldsBase64, mode, value, condition)` 返回 `HashFieldTtlOutcome[]`，顺序与
`fieldsBase64` 一致。单行与批量（勾选的行）共用它；`mode` / `condition` 复用 key 级的 `TtlMode` / `TtlCondition`。

- **校验同 key 级**（`task::validate_ttl_spec`）：`persist` 不带条件；非 `persist` 必须有 `value`；`relative`
  至少 1 秒，`absolute` 必须在未来——这些形状在服务端等于立刻删掉字段（回复码 2）。另限到期时刻不晚于
  9999 年（`MAX_FIELD_EXPIRY_UNIX`），理由见下面「新增字段带过期时间」。字段为空时什么都不发，回空数组。
- **条件 flag 在 `FIELDS` 之前**：`HEXPIRE key s NX FIELDS n f…`。key 级的 `EXPIRE key s NX` 放在末尾，
  照搬过来会被当成又一个字段名。条件不另登记能力：`HEXPIRE` 从有字段 TTL 起就带条件。
- **每 1000 个字段一条命令**（`HASH_TTL_CHUNK`），每块都是完整的命令。单 key，集群下所有块落在同一个节点。
  中途失败直接报错，前面的块已经生效；前端失败后整页重读。
- **逐格回复码直译成结局**：`HEXPIRE` / `HEXPIREAT` 的 -2 `missing`、0 `conditionNotMet`、1 `applied`、
  2 `deleted`；`HPERSIST` 的 -2 `missing`、-1 `noTtl`、1 `applied`。认不出的码、格数不符都报错，不编造结局。
- 结果包 `guard(hashFieldTtl)`，入口 `require(hashFieldTtl)`。

### 新增字段带过期时间

`redis_set_hash_field` 的 `ttl`（`HashFieldInitialTtl`：`relative` 秒数 / `absolute` unix 秒，没有 persist——
「不过期」就是不传）。不传是保存语义：值变、原有的过期时间不变（[capabilities](capabilities.md)「Hash 保存」）。
传了就写值并**以给定的过期时间覆盖原有的**，要求 `hashFieldTtl` 可用，校验同上：

| 条件 | 做法 |
|---|---|
| `hashSetEx.usable` | `HSETEX key EX seconds FIELDS 1 field value`（绝对时刻是 `EXAT unix-seconds`），结果包 `guard(hashSetEx)` |
| 否则 `scripting.usable` | `SET_HASH_FIELD_WITH_TTL_SCRIPT`：`HSET` → `HEXPIRE` / `HEXPIREAT`，结果包 `guard(scripting)` |
| 都不满足 | 拒绝（`CapabilityUnsupported`），**绝不退回裸 `HSET`** |

不能拆成两条发：中间会留下一个永久字段。脚本没有回滚，`HSET` 之后那一步报错同样会留下永久字段，所以：

- **权限在脚本开头查**（`redis.acl_check_cmd`，Redis 7.0 起有，走到这里的服务端一定有它）。被拒时回一条与服务端
  同形的 `NOPERM … run the 'hexpire' command`，照常映射成点名 `HEXPIRE` 的 `PermissionDenied`，什么都不写。
- **时间上限在 Rust 侧拦**：Redis 字段 TTL 的上限是 2^48-1 毫秒（约公元 10889 年），超出时 `HEXPIRE` 报错。
  9999 年给客户端与服务端的时钟差留足余量。

## Stream 写命令

`redis_stream_add`（`XADD`）、`redis_stream_delete`（`XDEL`）、`redis_stream_trim`（`XTRIM`），实现在
`values/stream_write.rs` 的 STREAM 写入段。界面一侧见 [frontend/stream-viewer](../frontend/stream-viewer.md)。

- **都是单 key 命令**，不走 pipeline，集群下按 key 的槽位路由，不涉及 `PipelineTarget` 与 CROSSSLOT。
- **`XDEL` 在一个命令内部分块**（`STREAM_ID_CHUNK`），每一块都是完整的 `XDEL key id…`，同一个 key 的块全部落在
  同一个节点。一次调用的 ID 数有上限（`MAX_STREAM_BATCH_IDS`）：勾选只来自已加载的行，到这个量级已经是误操作，
  所以它是命令而不是任务。返回实际删除数，不存在的 ID 不计，重复的 ID 先去掉（`unique_ids`）。ID 校验与分块（`stream_id_chunks`）、逐块发送与
  中途失败（`send_stream_chunks`）与「Stream 确认与认领」的两个命令、「Stream 恢复」的 `XNACK`、「Stream 引用策略」的
  `XACKDEL` / `XDELEX` 共用。
- **`XADD` 不带 `NOMKSTREAM`**：key 刚被别处删掉时会重新建出来，与 List 追加（`push_list_item`）一致。
  字段允许重名，行数与总字节上限与新建 key 共用 `key_write.rs` 的 `MAX_ROWS` / `MAX_INITIAL_BYTES`——
  追加一条消息和新建时写第一条是同一件事。
- **`XTRIM` 精确模式不带运算符**，只有近似模式发 `~`。`MAXLEN = N` 的 `=` 与 `MINID` 同在 6.2 加入，
  Redis 5 / 6.0 上是语法错误；不带运算符在所有版本上本来就是精确裁剪。`MINID` 由能力 `xtrimMinId`
  守入口并包 `guard`，见 [capabilities](capabilities.md)「功能入口守卫」。
- **`XTRIM` 的可选 `policy`**（`keepRef` / `delRef` / `acked`）写在阈值之后，不给就不写（同 `keepRef`），
  见「Stream 引用策略」。

### 错误

认得出的失败是 code 前缀 `redis.stream_` 的错误（见「错误」），句子在前端词典，服务端的英文原话不透出；
认不出的照常走 `RedisCommandFailed`，权限拒绝照常是 `PermissionDenied`。各 code 与参数以 `error_codes.rs` 为准。
需要知道的语义：

- **`id_too_small` 的判据是 `last-generated-id`**，不是表里能看到的最大 ID：被删掉的条目也推高过它。
  文案必须说清这一点，否则用户会对着「明明比最大的那条大」的 ID 想不通。`0-0` 在新版本上单独报 `id_zero`，
  在 Redis 5 上服务端归到「不大于栈顶」那一句，得到的是 `id_too_small`；前端两种都原样显示。
- **`delete_partial`**：已经有块删成功之后才失败。`args` 只报「已确认」的条数——失败那一块可能已经在服务端执行
  （超时、断线）；原错误进 `cause`。`XDEL` 重复执行无害。**第一块就失败时原样返回原错误**：权限、类型错误各自的 code
  不能被它吞掉。超时、断线时这一块仍可能已在服务端执行，前端照样整体重读；重复执行有害的 `XNACK` 另报一个 code
  把这一点说出来，见「Stream 恢复」。
  回复形状不对同样按中途失败报：命令已经执行了，只是说不清结果。`ack_partial` / `claim_partial` / `nack_partial` /
  `ack_delete_partial` / `delete_ex_partial` / `autoclaim_partial` 同理（后者按轮而不是按块，见「Stream 恢复」）。
- **`entry_missing` / `field_missing` / `field_mismatch`** 是字段重取的三种对不上，见「完整值重取」。
- 格式类（`invalid_id`、`invalid_fields`、`invalid_threshold`、`too_large`、`too_many_ids`）在拼命令时就拒绝，
  什么都不发。前端有同样的格式校验（`lib/streamWrite.ts`），后端这一道不能省。同一个 code 说的是不同的东西时
  由 `args` 区分：`invalid_id` 的 `form`（追加的 ID、条目 ID、组位置、认领起点）、`too_many_ids` 的 `operation`、
  `invalid_threshold` 的 `strategy`、`invalid_count` 的 `what`，词典按它们各出一整句。

e2e：`tests/redis_stream_write.rs`，凡是两个版本都该成立的在 Redis 7 与 Redis 5 上各跑一次。

## Stream 消费组读取

实现在 `values/stream_groups.rs` 的「STREAM 消费组（只读）」段，都走 `session_runtime`，只读会话也能读。

| 命令 | 形状 |
|---|---|
| `redis_get_stream_groups` | `(connectionId, keyBase64) → StreamGroup[]`：`{ name: RedisText, consumers, pending, lastDeliveredId, entriesRead, lag }`（`XINFO GROUPS`） |
| `redis_get_stream_consumers` | `(connectionId, keyBase64, groupBase64) → StreamConsumer[]`：`{ name: RedisText, pending, idleMs, inactiveMs }`（`XINFO CONSUMERS`） |
| `redis_get_stream_pending_summary` | `(connectionId, keyBase64, groupBase64) → StreamPendingSummary`：`{ count, minId, maxId, consumers: { name: RedisText, count }[] }`（`XPENDING key group`） |
| `redis_get_stream_pending` | `(connectionId, keyBase64, groupBase64, query) → StreamPendingPage { entries: StreamPendingEntry[], next }`：行是 `{ id, consumer: RedisText, idleMs, deliveries }`；`query` 是 `StreamPendingQuery { start, end, count, consumerBase64?, minIdleMs? }` |

- **名字是字节。** 组名、消费者名是任意字节，而且要原样发回服务端，所以读侧是不截断的 `RedisText`
  （`totalBytes` 恒为空），参数是 `groupBase64` / `consumerBase64`，与「写入参数是字节」同一条规矩。
  前端的行键与参数一律 `base64Of(name)`，显示用 `textOf(name)`。
- **版本差异按「回复里有就填」处理，不按版本号判断。** `entriesRead` / `lag` 是 7.0 加的字段，`lag` 在服务端算不出时
  回 nil，两种情况都是 `null`；`inactiveMs` 是 7.2 加的，`-1` 表示从未成功交互过。7.2 同时改了 `idle` 的含义
  （从「上次被投递」变成「上次尝试交互」），`idleMs` 是原值，不替它统一解释。XINFO 里认不出的字段跳过。
- **PEL 明细按 ID 升序、ID 区间分页，与条目分页同一个语义。** `next` 是这次扫描到的最后一个 ID，续页以 `(next`
  为 `start` 开排他，`(` 前缀由 `close_exclusive_bound` 换成相邻 ID（5.x / 6.0 不认 `(`），区间必然为空时不发命令；
  `next` 为 null 表示区间扫完了。**读没读完只看 `next`，不看这页满没满**：按闲置筛选时页可能不满甚至为空而没读完。
  `count` 是 1 至 `MAX_STREAM_PENDING_COUNT`，越界报 `redis.stream_invalid_count`，什么都不发。回复形状不对时整次报错
  而不是跳过那一行：悄悄少一行会让界面以为读全了。
- **`minIdleMs` 由后端筛，不发 `XPENDING … IDLE`**（`get_stream_pending`）。带 `IDLE` 时不满足的条目不消耗 `COUNT`，
  满足条件的稀疏时单条命令会扫完整个区间、在几十万条的 PEL 上阻塞实例。后端逐批发不带 `IDLE` 的
  `XPENDING key group start end COUNT n [consumer]`（每批 `PENDING_SCAN_BATCH` 行），在本地按闲置过滤，直到凑满 `count`、
  本次扫描到 `MAX_PENDING_SCAN` 行、或区间扫完；与 `XAUTOCLAIM`、`redis_bitpos` 同一原则——一次调用的服务端工作量有界，
  没扫完由 `next` 接着读。凑满时 `next` 是凑满的那一行（同一批后面的行下次重扫）。每批单独借一次连接。不筛闲置时一条命令
  就够，`COUNT` 本身就是上界。`0` 与不给等价。顺带所有版本都能筛（`IDLE` 是 6.2 才有的），没有能力项。
- **已释放的条目（闲置 `-1`）满足任何最小闲置**，与服务端 `IDLE` 的判法一致：服务端拿「现在 − 最后投递时间」比，
  释放把最后投递时间置成了 0（Redis 8.12 e2e 实测：`IDLE 999999999` 照样回它们）。这也与「任何认领都能立刻拿到它们」一致。
- **`deliveries` 可能是 `LLONG_MAX`**（`XNACK FATAL` 的标记），超出 JS 的安全整数，到前端已经失真。
- **被 `XNACK` 释放、还没被人认领的条目**：`consumer` 是空串、`idleMs` 是 `-1`（最后投递时间被置 0），
  汇总的 `consumers` 里不算在任何消费者头上，所以各消费者的条数之和可以小于 `count`。
- **对象不在了有专门的 code**（`translate_group_error`）：组被删掉是 `redis.stream_no_group`；key 被删掉时
  `XINFO` 报 `redis.stream_key_missing`，而 `XPENDING` 对不存在的 key 回的也是 `NOGROUP`，得到 `redis.stream_no_group`。

e2e：`tests/redis_stream_groups.rs`，老语法与最小闲置筛选在 Redis 7 与 Redis 5 上各跑一次；扫描上限与 `next` 续查用一万多条的
PEL 验证；已释放条目的判法在 Redis 8 上与服务端自己的 `IDLE` 对照；非 UTF-8 的组名与消费者名用旁路直连按字节造。

## Stream 确认与认领

实现在 `values/stream_pel.rs` 的「STREAM 消费组：确认与认领」段，走 `writable_runtime`，只读会话拒绝。界面一侧见
[frontend/stream-viewer](../frontend/stream-viewer.md)「确认与认领」。

| 命令 | 形状 |
|---|---|
| `redis_stream_ack` | `(connectionId, keyBase64, groupBase64, ids) → number`：`XACK`，返回实际确认数 |
| `redis_stream_claim` | `(connectionId, keyBase64, groupBase64, consumerBase64, minIdleMs, ids) → string[]`：`XCLAIM … JUSTID`，返回认领到的 ID |

- **ID 校验、上限、分块、中途失败与 `XDEL` 一致**（见「Stream 写命令」）：只收完整 ID，一次至多 `MAX_STREAM_BATCH_IDS` 个，
  按 `STREAM_ID_CHUNK` 分块；第一块失败原样返回，之后失败报 `redis.stream_ack_partial` / `redis.stream_claim_partial`，
  只说已确认的部分。`XCLAIM` 每一块都带 `JUSTID`。
- **重复的 ID 先去掉**（`unique_ids`，保留第一次出现的顺序）：`XCLAIM … JUSTID` 会把重复的 ID 在回复里列几次
  （e2e 实测 8.12），认领数就虚高了；`XACK` 重复无害，一并去掉，返回的条数才与「勾了几条」可比。
- **认领只带 `JUSTID`**：不递增投递次数。界面上把消息转给另一个消费者是管理动作，不是一次投递；投递次数是死信判断的依据。
  `XCLAIM` 的 `IDLE` / `TIME` / `RETRYCOUNT` / `FORCE` / `LASTID` 是文档标明的内部参数，不发。认领会把闲置时间清零。
- **`minIdleMs` 是乐观并发检查。** 闲置只会增长，除非消息被重新投递或被别人认领；按读取时看到的闲置时间认领，等于
  「只认领我看到之后没人动过的」。不在 PEL 的、闲置不足的不认领，也不报错，由返回值的差额说出来。
- **目标消费者名不能为空**（`redis.stream_invalid_consumer`）：服务端会真的建出一个叫空串的消费者。
- **对象不在了**：`XCLAIM` 对不存在的组或 key 报 `NOGROUP`，翻成 `redis.stream_no_group`（`translate_group_error`）；
  **`XACK` 对不存在的组或 key 回 0 而不报错**，调用方确认后重读组表才认得出来。

版本差异（e2e 实测，两种都按服务端的回复走，不按版本号判断）：

| 情形 | Redis 7.0+ | Redis 5 / 6 |
|---|---|---|
| 认领一条条目已被 `XDEL` 的 PEL 引用 | 不认领，并把它从 PEL 清掉 | 照常认领，`JUSTID` 回出它的 ID，引用留在 PEL 里 |
| 认领给新名字但一条都没认领到 | 消费者照样建出来（空的） | 不建 |
| `XACK` 一条条目已被删除的 PEL 引用 | 从 PEL 移除，计 1 | 同左 |

e2e：`tests/redis_stream_groups.rs`，凡是两个版本都该成立的在 Redis 7 与 Redis 5 上各跑一次。

## Stream 组管理

实现在 `values/stream_groups.rs` 的「STREAM 消费组：组管理」段，走 `writable_runtime`，只读会话拒绝。界面一侧见
[frontend/stream-viewer](../frontend/stream-viewer.md)「组管理」。

| 命令 | 形状 |
|---|---|
| `redis_stream_create_group` | `(connectionId, keyBase64, groupBase64, startId)`：`XGROUP CREATE` |
| `redis_stream_destroy_group` | `(connectionId, keyBase64, groupBase64) → bool`：`XGROUP DESTROY`，组是否存在过 |
| `redis_stream_set_group_id` | `(connectionId, keyBase64, groupBase64, id)`：`XGROUP SETID` |
| `redis_stream_delete_consumer` | `(connectionId, keyBase64, groupBase64, consumerBase64) → number`：`XGROUP DELCONSUMER`，随之从 PEL 抹掉的待确认数 |

- **位置只收三种形态**（`check_group_position`）：`$`（末尾）、`0`（开头）、完整的 `<ms>-<seq>`，建组起点与 `SETID`
  共用。服务端还收只写毫秒的 `<ms>`（按 `<ms>-0`），界面不用，拼命令时就拒绝（`redis.stream_invalid_id`）。
- **建组不带 `MKSTREAM`**：查看器开着说明 key 在；key 刚被别处删掉时报错，不悄悄建一个空 Stream。
- **建组的组名不能为空**（`redis.stream_invalid_group`）：各版本服务端都收空名字并真的建出一个叫空串的组。
  另外三个命令不拦空名字：别处建出来的空名字组与消费者要能清理掉。
- **`SETID` 不发 `ENTRIESREAD`**：它是服务端算 `lag` 用的内部状态，手填只会把 `lag` 算错。`SETID` 不动 PEL。
- **不存在不一定报错**：`DESTROY` 对不存在的组回 0（`false`），`DELCONSUMER` 对不存在的消费者回 0；
  调用方据此说「已不存在」，不当成失败。
- **错误翻译**（`translate_group_error`，与消费组读取、确认与认领共用）：`BUSYGROUP` → `redis.stream_group_exists`；
  `NOGROUP` → `redis.stream_no_group`；key 不存在时四个子命令都回 `ERR The XGROUP subcommand requires the key to exist…`，
  翻成 `redis.stream_key_missing`。英文原话在 Redis 5 / 6 / 7 / 8 与 Valkey 8 上一致。

实测、界面要说清的服务端行为（Redis 5 / 7 / 8 一致）：

| 情形 | 结果 |
|---|---|
| `SETID` 往回后，`>` 读到一条还在 PEL 里的消息 | 持有者换成读到它的消费者，投递次数**重置为 1**（不是加一） |
| `SETID` / 建组的 ID 大于 Stream 里最大的 ID | 照收，之后新消息的 ID 要超过它才会投递 |
| `DELCONSUMER` | 它持有的条目直接从 PEL 删除，不转给别人；组的 `pending` 随之减少 |

e2e：`tests/redis_stream_groups.rs`，在 Redis 7 与 Redis 5 上各跑一次：三种起点之后各自收到什么、重名、key 不存在
（且没有被建出来）、`DESTROY` 的返回值、`SETID` 往回 / 往前 / `$`、`DELCONSUMER` 的返回值与 PEL、只读会话、非 UTF-8 的组名与消费者名。

## Stream 恢复

实现在 `values/stream_pel.rs` 的「STREAM 消费组：恢复与清理」段，走 `writable_runtime`，只读会话拒绝。界面一侧见
[frontend/stream-viewer](../frontend/stream-viewer.md)「恢复」。

| 命令 | 形状 |
|---|---|
| `redis_stream_autoclaim` | `(connectionId, keyBase64, groupBase64, consumerBase64, minIdleMs, start, limit) → StreamAutoclaimResult { claimed: string[], deleted: string[], next }`：`XAUTOCLAIM … JUSTID` |
| `redis_stream_nack` | `(connectionId, keyBase64, groupBase64, ids, mode) → number`：`XNACK key group MODE IDS n id…`，`mode` 是 `silent` / `fail` / `fatal`，返回放回 PEL 的条数 |

- **两者都由能力守入口并包 `guard`**：`xautoclaim`（6.2 起）、`xnack`（Redis 8.8 起），命令级判据，见
  [capabilities](capabilities.md)「功能入口守卫」。
- **`XAUTOCLAIM` 一次调用有界、返回续查位置**，与 `redis_bitpos` 的 `scannedToByte` 同理：后端循环发
  `XAUTOCLAIM … COUNT n JUSTID`，每轮 `COUNT` 是 `AUTOCLAIM_BATCH`（最后一轮取到 `limit` 的剩余量），直到游标回到
  `0-0`、认领数到 `limit`，或轮数到 `MAX_AUTOCLAIM_ROUNDS`。万一服务端回得比 `COUNT` 多，剩余量饱和到 0 就停，
  不发 `COUNT 0`；多认领的照实带回、不截断（它们确实已经转走了）。服务端每轮至多扫 `COUNT × 10` 条 PEL，所以单条命令的阻塞
  与一次调用的总耗时都有上界。每轮单独借一次连接，轮与轮之间交互命令可以插队。`next` 是下一次的 `start`。
- **参数在拼命令时就拒绝**：`start` 只收完整 ID（从头是 `0-0`，`redis.stream_invalid_id`）；`limit` 是 1 至
  `MAX_AUTOCLAIM_LIMIT`（`redis.stream_invalid_count`）；目标消费者名不能为空（`redis.stream_invalid_consumer`，同认领）。
- **只带 `JUSTID`**，理由同「Stream 确认与认领」：不递增投递次数。目标消费者不存在时会被建出来。
- **回复两种形状都认**（`parse_xautoclaim`）：7.0 起 `[next, claimed, deleted]`，6.2 是 `[next, claimed]`。
  `JUSTID` 下 `claimed` 是一串 ID（e2e 实测）。`deleted` 是条目已不存在、服务端顺手从 PEL 清掉的 ID；6.2 上恒空，
  那里这些引用照常被认领。同一次调用里 `deleted` 去重计数。
- **悬空引用也占 `COUNT`**（e2e 实测）：`COUNT 2` 扫到「1 条正常 + 1 条已删除」时认领 1 条、清掉 1 条。
  后端按认领数而不是按扫过的条数判断有没有到 `limit`，所以下一轮只补余量。
- **中途失败**：第一轮失败原样返回（经 `translate_group_error`，组或 key 不存在是 `redis.stream_no_group`）；
  之后失败报 `redis.stream_autoclaim_partial`，只说已认领与已清理的部分——前几轮已经生效，不能当没发生。重做是安全的：
  已认领的闲置已经清零，`JUSTID` 也不加投递次数。
- **`XNACK` 的 ID 校验、上限、分块与中途失败同 `XACK`**（`stream_id_chunks` / `send_stream_chunks`），每一块自带
  `IDS n`，重复的 ID 先去掉（同一条命令里写几次就释放几次，`silent` 每次都减一，e2e 实测）。不发 `RETRYCOUNT` / `FORCE`：
  文档标明是内部参数。中途失败报 `redis.stream_nack_partial`；**重复释放不是无害的**——`silent` 每次都把投递次数再减一，
  所以文案提示重新加载后只勾没释放的。**第一块（或唯一一块）超时、断线**时同样可能已经释放了：报
  `redis.stream_nack_outcome_unknown`（`unknown_nack_fault`），原错误进 `cause`。它不是中途失败（不带 `_partial`，
  一条都没确认），也不在前端「写之前就被拒」的名单里，所以前端的处理与原错误（通常是 `redis.command_failed`）相同：
  整体重读。其它错误（`NOGROUP`、权限、类型）照原样。判据是 redis-rs 的 `is_io_error` / `is_timeout` /
  `is_connection_dropped`（`outcome_unknown`）。

实测的 `XNACK` 行为（Redis 8.12）：

| 情形 | 结果 |
|---|---|
| 释放后 | 持有者为空、`XPENDING` 的闲置是 `-1`；不从 PEL 移除；汇总里不算在任何消费者头上 |
| 投递次数 | `silent` 减一、到 0 为止；`fail` 不变；`fatal` 置为 `LLONG_MAX` |
| 不在 PEL 里的 ID | 不计 |
| 已经释放过、没人认领的 | 照样计 1（再释放一次） |
| 之后的认领 | `XCLAIM` / `XAUTOCLAIM` 不论最小闲置时间都能拿到；`XREADGROUP … CLAIM` 优先投递它们 |
| 组或 key 不存在 | `NOGROUP`，翻成 `redis.stream_no_group` |

e2e：`tests/redis_stream_groups.rs`。`XAUTOCLAIM` 在 Redis 7 与 Redis 8 上各跑一次（`limit` 截断与 `next` 续查、
跨轮、清理悬空引用、`JUSTID` 不加投递次数），Redis 5 上被入口守卫拒绝、判错时降级；`XNACK` 在 Redis 8 上跑三种模式，
Redis 7 上被拒绝、判错时降级；只读会话两者都拒绝。

## Stream 引用策略

`XDEL` 与不带策略的 `XTRIM` 只删条目，消费组 PEL 里对它们的引用留着悬空。Redis 8.2 起删除可以带一个引用策略
（Valkey 9.2 起有 `XACKDEL` 与 `XDELEX`，`XTRIM` 的策略参数还不认），实现在 `values/stream_write.rs` 的
「STREAM：带引用策略的删除」段与 `stream_trim`，走 `writable_runtime`，只读会话拒绝。
界面一侧见 [frontend/stream-viewer](../frontend/stream-viewer.md)「引用策略」。

| 命令 | 形状 |
|---|---|
| `redis_stream_ack_delete` | `(connectionId, keyBase64, groupBase64, ids, policy) → StreamDeleteOutcome[]`：`XACKDEL key group POLICY IDS n id…` |
| `redis_stream_delete_ex` | `(connectionId, keyBase64, ids, policy) → StreamDeleteOutcome[]`：`XDELEX key POLICY IDS n id…` |
| `redis_stream_trim` | 多一个可选 `policy`，写在阈值之后：`XTRIM key MAXLEN [~] n POLICY` |

`policy`（`StreamRefPolicy`）：

| 值 | 含义 |
|---|---|
| `keepRef` | 删除条目，保留所有组 PEL 里的引用——与 `XDEL` / 不带策略的 `XTRIM` 相同 |
| `delRef` | 删除条目，并从所有组的 PEL 里移除对它们的引用 |
| `acked` | 只删除已被所有组读取并确认的条目；还有组没读到或没确认的跳过 |

- **能力**：`XACKDEL` 由 `xackdel`、`XDELEX` 由 `streamRefPolicy`、`XTRIM` 的策略由 `xtrimRefPolicy` 守入口并包 `guard`，
  都是未知时禁用，见 [capabilities](capabilities.md)「三态与 `usable`」。`xtrimRefPolicy` 是参数级判据（Redis 8.2 起），
  不认的服务端对 `XTRIM` 回 `syntax error`；同时带 `MINID` 时先认策略（它新得多）。
- **`StreamDeleteOutcome` 按回复码的值直译**，顺序同 `ids`：1 → `deleted`、-1 → `missing`、2 → `referenced`。
  两个命令的文档里回复码列出的顺序不同，按位置猜会译反。认不出的码、格数与这一块的 ID 数不符都整块报错
  （`absorb_outcomes`）：少一格，后面每个 ID 的结局都会错位。
- **策略总是写出来**，`keepRef` 也写：命令形状与界面上摆出的一致。不发也行，服务端默认就是 `KEEPREF`。
- **ID 校验、上限、分块与中途失败同 `XDEL`**，每一块自带 `IDS n`。中途失败报 `redis.stream_ack_delete_partial` /
  `redis.stream_delete_ex_partial`，只说已确认处理的条数与其中删掉的条数。两者重复执行都无害：删掉的、确认掉的第二次回 -1。

实测（Redis 8.12；`XACKDEL` / `XDELEX` 各行在 Valkey 9.2.2 上同样成立，不同的单列一行），文档没写清或写法不同的以这张表为准：

| 情形 | 结果 |
|---|---|
| `XACKDEL` 的 -1 | 这个组的 PEL 里没有它：既没确认也没删。条目在流里、只是这个组没读到，同样是 -1 |
| `XACKDEL` 对不存在的组或 key | 不报错（不同于 `XNACK` 的 `NOGROUP`），逐个回 -1，什么都没动 |
| `XACKDEL` 对条目早已被删的悬空引用 | 回 1，引用离开这个组的 PEL |
| `XACKDEL … ACKED`，别的组还有引用 | 回 2：已在这个组确认掉，条目留着 |
| 「还有引用」的判据 | 在某个组的 PEL 里，**或者**还没投递给某个组（ID 大于它的 last-delivered-id）。建在末尾（`$`）的组不算引用 |
| `XDELEX … ACKED`，Stream 没有消费组 | 回 1，照删（文档说可能回 2，实测不是） |
| `XDELEX` / `XACKDEL` 对不存在的 key | 每个 ID 都是 -1 |
| `XDELEX … ACKED`，有消费组，ID 不在流里 | 两家不同。Redis 8.12 先判「还有引用」：ID 大于某个组的 last-delivered-id 就回 2，哪怕条目早被别处删掉；Valkey 9.2.2 回 -1。ID 小于所有组的 last-delivered-id 时两家都回 -1 |
| `XTRIM … ACKED` | 跳过还有引用的条目、删掉其余的，不在第一条还有引用的条目处停住；所以裁剪后长度可能仍大于保留条数 |
| `XTRIM … DELREF` | 删除数同 `KEEPREF`，PEL 里对被删条目的引用一并移除 |
| 策略写在阈值之前 | 服务端把它当成阈值，报 `value is not an integer` |
| Redis 7 / Valkey 9.1 及更早 | 没有 `XACKDEL` / `XDELEX`（unknown command），`XTRIM` 带策略报 `syntax error` |
| Valkey 9.2 | 有 `XACKDEL` / `XDELEX`；`XTRIM` 带策略仍报 `syntax error`（9.2.2 实测） |

e2e：`tests/redis_stream_groups.rs`。`XACKDEL` / `XDELEX` 的用例在 Redis 8 与 Valkey 9.2 上各跑一次：三种策略对两个组 PEL 的
实际效果（`XPENDING` 观察）、`acked` 下仍有引用的回 2、`acked` 下不在流里的 ID（上表两家不同的那一行）、没有消费组时的 `XDELEX`、
key 与组不存在、过千条分块。`XTRIM` 带策略的删除数只在 Redis 8 上跑（Valkey 还不认）；Redis 7 上被入口守卫拒绝、
判错时降级（含 `XTRIM` 的 `syntax error`）；只读会话三者都拒绝。

## 位图

STRING 的位图查看模式（界面见 [frontend/bitmap-mode](../frontend/bitmap-mode.md)）用四个命令，实现在 `values/bitmap.rs` 的
BITMAP 段；全量计数另有任务 `bitcount`，见 [tasks](tasks.md)「位图计数：块是单位」。

| 命令 | 形状 |
|---|---|
| `redis_get_string_range` | `(connectionId, keyBase64, offset, length) → StringRange { strlen, data }` |
| `redis_set_bit` | `(connectionId, keyBase64, offset, value) → 原值` |
| `redis_bitpos` | `(connectionId, keyBase64, bit, startByte) → BitposResult { position?, scannedToByte, strlen }` |
| `redis_bitcount` | `(connectionId, keyBase64) → 1 的个数` |

- **都是单 key 命令**，pipeline 一律 `PipelineTarget::Key`，集群下不涉及按节点分组与 CROSSSLOT。
- **窗口不是截断。** `redis_get_string_range` 是 `STRLEN` + `GETRANGE offset (offset+length-1)` 一个 pipeline，
  与 STRING 截断窗口共用 `string_window_probe`（起点参数化，`GETRANGE` 闭区间的末下标有单测）。`data` 是这一段
  真实存在的字节，`total_bytes` 恒为空，值的总长另放 `strlen`：窗口是有意的局部，挪用 `total_bytes` 会让读到它的
  代码以为「这个值被截断了，只读」。`length` 上限以 `STRING_RANGE_MAX_LENGTH` 为准。两格的错误都如实抛出——
  `STRLEN` 读作 0 会让界面说「值是空的」。key 不存在时两格是 0 与空串，不是错误。
- **`redis_set_bit` 不动 TTL**，不需要 `set_string_value` 那套 `KEEPTTL` 保护；返回原值，前端拿它判断这一位是不是被
  别处改过。offset 落在值之外会补零扩展，要不要发由前端判断；后端只拦上限 `SETBIT_MAX_OFFSET`（2³² − 1）与
  `value` 非 0 / 1，拦在借连接之前。key 刚被别处删掉时会重新建出来（没有 TTL），与 `push_list_item`、`XADD` 一致。
- **`redis_bitpos` 分块且有上限**：`BITMAP_CHUNK_BYTES` 一块发 `BITPOS key bit start end`，一次调用最多扫
  `BITPOS_SCAN_LIMIT`，命中即返回，没命中返回下一次该从哪个字节接着找（`scannedToByte`，不含）。
  `BITPOS` 在长串 0 / 1 上是 O(N) 的，分块让单条命令的阻塞有界，上限让一次点击的耗时有界，不必为它开任务。
  **`end` 每块都显式给**：不给 `end` 找 0 时，全 1 的值回的是「末尾之后」的越界位置而不是 -1。
  多回一个 `strlen`，前端靠 `scannedToByte < strlen` 分辨「上限到了，还能继续」与「到末尾了」。
- **`redis_bitcount` 只收不超过 `BITMAP_CHUNK_BYTES` 的值**，更大的报 `InvalidCommand`，走任务。它发的是
  `STRLEN` + `BITCOUNT key 0 (chunk-1)` 一个 pipeline 而不是先量再数：两步之间值被写大了，一条不带范围的
  `BITCOUNT` 就会扫过整个大值；带着范围发，服务端的工作量恒有上界。
- **不按能力分支。** 用到的都是老形态：`GETRANGE`、`SETBIT`、按字节范围的 `BITCOUNT`（2.6）、`BITPOS`（2.8.7）。
  刻意不用 7.0 的 `BIT` 单位——字节单位加前端按位查已经够用，用了反而要登记能力、要在老版本上降级。

e2e：`tests/redis_bitmap.rs`——位序（`SETBIT k 0 1` 之后是 `0x80`）、原值与 TTL、越界扩展、全 1 找 0、跨 1 MiB 块的命中、
16 MiB 上限与续查、分块计数之和、只读会话，以及集群下每条命令的落点（看 `rejected_calls`）。

## 不做

- **通用的「发一条命令」入口**（`runCommand`、结构化的 `redis_execute_command`）。有了它，
  整个应用的功能路径迟早都从那里走，后端退化成透传管道，开头那一串问题全部回来；
  只读守卫也会因为同时要管 CLI 与功能路径而站错位置。CLI 的唯一入口是 `redis_execute_cli`，
  整行由后端解析（`services/cli.rs`）——留一个「方便时可以绕过分层」的后门，分层迟早会被绕。
- **`redis_get_key_detail`：一个命令返回整个 key 的值。** 它的签名撑不起来：六种类型的分页语义
  要塞进一个签名，Hash / Set 要游标、List / ZSet 要下标、Stream 要 ID 区间，参数退化成一个
  大 union，返回的 cursor 每种类型含义还不一样。补全它只会得到一个谁都不想用的命令，
  所以拆成按类型的取值命令。
- **算 diff 的保存命令**，见「一个用户动作一个命令」。
- **key 名参数用非标签联合 `string | { base64 }`**，见「写入参数是字节」。
- **给 `RedisText` 的空字段加 `skip_serializing_if` 省体积。** 前端有 `=== null` 的判断，拿到 `undefined`
  会悄悄漂移；为一页几十 KB 不冒这个险。

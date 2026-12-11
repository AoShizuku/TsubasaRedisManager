# JSON

覆盖：`src-tauri/src/services/json.rs`、`src-tauri/src/services/json_input.rs`、`src-tauri/src/services/values/full_value.rs`（`ValueRef::Json`）、`src-tauri/src/models.rs`（`JsonMeta::new`、`JsonTextBudget`）、`src-tauri/src/commands/redis.rs`（`redis_json_*`）、`src-tauri/tests/redis_json.rs`（树、文本视图、写与查询）

JSON key 的 `TYPE` 是 `ReJSON-RL`，类型 id 是 `json`；类型识别与元信息头见 [ipc-contract](ipc-contract.md)「类型识别」。
这里是查看器的读写路径：树、文本视图与写回、JSONPath 查询。它有自己的分页语义——定位符是**路径**，对象按字段名、数组按下标——
和别的五种类型都不一样（[ipc-contract](ipc-contract.md)「参数形状按分页语义」）。

四种服务端的路径方言、回复形状、对 ACL 的归类都不一样。下面每一条都是对着真服务端测出来的，
读写路径上用到的那些在 `tests/redis_json.rs` 里有断言。

## 实测

服务端：Redis 8.12（`redis:8-alpine`，自带全部模块）；Redis Stack 7.2（`redis/redis-stack-server:7.2.0-v18`，RedisJSON 2.6）；
Valkey 9 + valkey-json（`valkey/valkey-bundle`）；Dragonfly。e2e 矩阵就是这四家，见 [development](../development.md)。
会话固定 RESP2，下面的回复形状都是 RESP2 的。

### 行为

| 行为 | Redis 8.12 | Stack 7.2 | valkey-json | Dragonfly |
|---|---|---|---|---|
| `TYPE` | `ReJSON-RL` | 同左 | 同左 | 同左 |
| 根路径 `JSON.SET key $ …` 之后的 key TTL | 保留 | 保留 | **清掉** | **清掉** |
| 子路径写之后的 key TTL（`SET`、`DEL`、`ARRAPPEND`、`ARRINSERT`、`NUMINCRBY`、`STRAPPEND`、`TOGGLE`、`CLEAR`、`MERGE $`） | 保留 | 保留 | 保留 | 保留 |
| 对象键的顺序 | 插入序 | 插入序 | 插入序 | **字典序** |
| 输入里的重复键 | 后一个生效 | 后一个生效 | 后一个生效 | **前一个生效** |
| `NX` / `XX` 不满足 | nil | nil | nil，或 `NONEXISTENT …`（父路径不在）、`OUTOFBOUNDARIES …`（下标越界）、`ERROR Cannot insert …`（父节点不是对象） | nil |
| key 不存在时 `JSON.SET key P v XX` | nil | nil | `SYNTAXERR A new Valkey key's path must be root` | `ERR no such key` |
| 父路径不存在时 `JSON.SET` | nil | nil | `NONEXISTENT …` | `ERR syntax error` |
| 下标越界时写入 | `ERR array index out of range` | 同左 | `OUTOFBOUNDARIES …` | `ERR syntax error` |
| key 是别的类型时 `JSON.GET` | `Existing key has wrong Redis type` | 同左 | `WRONGTYPE Not a JSON document key` | `WRONGTYPE …` |
| key 是 STRING 时 `JSON.SET key $ …` | 拒绝 | 拒绝 | 拒绝 | **把它覆盖成 JSON**（Hash、List 会拒绝） |
| 超出 i64 / u64 范围的整数 | 存成浮点（`1.2345678901234568e29`），`TYPE` 是 number | 同左 | 原样，`TYPE` 是 number | 原样，但 **`TYPE` 报 string，`STRLEN` 回数字的位数** |
| u64 的最大值 | integer | integer | **number** | integer |
| `-0.0` / `1E5` 读回来 | `-0.0` / `100000.0` | 同左 | `-0.0` / `1E5` | **`0.0`** / `100000.0` |
| 嵌套深度 | 128 层报错 | 同左 | 128 层可以，1000 层报 `LIMIT` | 64 层可以，100 层就报 `failed to parse JSON` |
| 非 UTF-8 的字符串值、字段名 | 拒绝 | 拒绝 | **接受**，`JSON.GET` 原样回非 UTF-8 的字节 | 拒绝 |
| `JSON.STRLEN` 的单位 | UTF-8 字节（`"中文ab"` 是 8） | 同左 | 字节 | UTF-8 字节 |
| 只有 `+@read` 的 ACL 用户执行 JSON 读命令 | 可以 | **不行**（JSON 命令不在 `@read` 里，要逐条授权） | 可以 | **不行**（同左） |
| 同上，`MULTI` / `EVAL` | 不行 | 不行 | 不行 | 不行 |
| `JSON.DEBUG MEMORY key P` | `[n]`，路径不在 `[]` | 同左 | 同左；key 不在是 nil | 容器 `[n]`，**标量 `[0]`**；key 不在、路径被拒报错 |
| 根路径写回脚本（`json::ROOT_WRITE_SCRIPT`） | TTL 保留；STRING、不存在的 key 回 0，不动 | 同左 | 同左 | 同左 |
| 跨实现 `DUMP` / `RESTORE` | 拒绝 | 拒绝 | 拒绝 | 拒绝 |

`JSON.GET` 回的文本就是服务端自己存的值：只要后续不经过 JavaScript 数值，大整数、`1.0`、`-0.0` 都不会变
（各家存成什么见上表）。只读 ACL 用户要连得上还得有 `PING`（建连要发，它在 `@connection` 里，不在 `@read` 里）。

### 内存与文本

`MEMORY USAGE` 与整份 `JSON.GET` 的文本字节数之比（文本 ÷ 内存），20 万个元素的数组：

| 元素 | Redis 8.12 | Stack 7.2 | valkey-json | Dragonfly |
|---|---|---|---|---|
| 个位整数 | 1.53 | 0.19 | 0.11 | 0.12 |
| 浮点数 | 1.62 | 0.64 | 0.45 | 1.00 |
| 短字符串 | 0.90 | 0.56 | 0.51 | 0.55 |
| 小对象 | 0.36 | 0.10 | 0.29 | 0.15 |

Redis 8 把数字数组按 2 的幂容量紧凑存储（每项 8 字节），文本反而比内存大；Dragonfly 的数组也按容量计。
所以内存只能当「文本大概多大」的估计，见「文本」。

### 回复形状

| 命令 | 回复（四家相同，valkey-json 的类型词是 simple string，别家是 bulk string） |
|---|---|
| `JSON.TYPE` / `OBJLEN` / `ARRLEN` / `STRLEN` 对一条只匹配一处的 `$` 路径 | `[x]`；类型不符时长度命令回 `[nil]`；路径不存在 `[]` |
| 切片 `P[a:b]`（`b` 不含） | 每个元素一项、按位置排列：`TYPE` 是 `[t1, t2, …]`，长度命令是 `[n, nil, …]`；越界的部分不匹配，整个越界是 `[]`。四家都支持 |
| 对对象做切片 | `[]` |
| `JSON.GET key P` | 「每个匹配一项」的 JSON 数组文本：`[v]`，没有匹配是 `[]` |
| `JSON.OBJKEYS` | `[[k1, k2, …]]`；对非对象 RedisJSON 回 `[nil]`，**valkey-json 与 Dragonfly 回 `[[]]`**，和空对象一样 |
| key 不存在时的 `JSON.TYPE` | nil（四家） |
| key 不存在时的长度命令、`OBJKEYS` | RedisJSON 报错；valkey-json 回 nil；Dragonfly 的 `OBJLEN` / `STRLEN` / `OBJKEYS` 报错、`ARRLEN` 回 nil |

RESP3 下 RedisJSON 与 Dragonfly 的 `JSON.TYPE` 多包一层（`[[t]]`），读的时候两种都接住，见 [ipc-contract](ipc-contract.md)「元信息头」。

### 路径方言

路径里的字段名，各家认的写法不一样，而且**同一家的不同命令对转义的解释也不一样**。测法：
U+0000–U+FFFF 的全部码点（除代理项），加上 U+E0000–E007F、U+E0100–E01EF、U+1D173–1D17A、U+1BCA0–1BCA3 这些格式字符与
U+1F600、U+10FFFD，每个放在名字的开头、中间、结尾，配上修剪后、去掉转义后的同名诱饵；读是逐个 `GET` 看读到的是不是它自己的值，
写是逐个 `JSON.SET … XX` 一个独有的哨兵值、再整份比对。

**单引号写法、转义 `\` 与 `'`**（`$['sq\'']`）：

| 服务端 | 结果 |
|---|---|
| Redis 8.12 | 读写都对，**除了以 U+0020 开头的名字**：开头的空格被修剪掉，`$[' ab']` 读写的都是 `ab` |
| Stack 7.2 | 同 Redis 8.12；另外 **`JSON.GET` / `JSON.TYPE` 会解掉单引号里的转义，`JSON.SET`、长度命令、`OBJKEYS`、`JSON.DEBUG` 不解**：`$['sq\'']` 读的是 `sq'`，写的、量长度的、列名单的却是 `sq\'`。有那个字段就**静默**写到它身上、读到它的长度与名单，没有就回 nil 或 `[]` |
| valkey-json | 全部读写对，除了含 NUL 与以 `\` 结尾的名字：`JSON.TYPE` 回 nil，其余命令报 `SYNTAXERR Invalid JSON path`。没有修剪 |
| Dragonfly | ASCII 里只认字母、数字、`-`、`.`、`_`，中文这类非 ASCII 可以、emoji 不行，别的一律 `ERR syntax error`（测过的码点里约 1.45 万个）；**首尾的 U+0009–000D、U+0020、U+00A0、U+1680、U+2000–200A、U+202F、U+205F、U+3000 被修剪掉**，`$['ab\t']` 读写的都是 `ab`。U+0085、U+2028、U+2029 与零宽、格式字符（U+FEFF、U+200B、U+180E、U+2060……）不修剪，是拒绝 |

**双引号写法、不转义**（`$["sq'"]`，用在带 `'` 的名字上）：Redis 8.12 与 Stack 7.2 的读写全部对；valkey-json 按 JSON 字符串解释双引号串，
原样放的控制字符（U+0000–U+001F）不合法，读回 `[]`（**静默**，像是「路径不存在」）、写报 `SYNTAXERR`，别的字符读写对（非 UTF-8 的字节也对）；
Dragonfly 一律拒绝带 `'` 的名字。

**点号写法**（`$.a`）：RedisJSON 连中文名都认不了，不能当公共写法。

结论：

- **路径里不放任何转义。** 有了转义，同一条路径在 Stack 7.2 上读写的是两个字段；没有转义，每条命令看到的是同一个名字。
- 不转义，`\` 就哪种引号里都放不进去，`'` 与 `"` 都有的名字也放不进去；带 `'` 的名字放进双引号，但不能再带控制字符（valkey-json）。
- 首尾空白被修剪，回的是另一个字段的值，不报错。
- 按「路径」里的拼法，读写在四家上都不会落到别的字段上，最坏是看得出来的拒绝。

### 开销

Redis 8.12，按 `SLOWLOG` 记的服务端执行时间：

| 操作 | 服务端耗时 |
|---|---|
| 20 万个键的对象：`OBJLEN` / `OBJKEYS` / `TYPE $.*` / 整份 `GET` | 62µs / 17.9ms / 22.5ms / 4.9ms |
| 100 万元素的数组（内存 48 MB）：`MEMORY USAGE` / `JSON.DEBUG MEMORY` | 7.9ms / 8.0ms（都会遍历整棵树，`SAMPLES` 没用） |
| 同上：整份 `GET` | 76.8ms |
| 同上：`TYPE $[0:200]` / 尾部 200 项 `GET` / 改中间一个字段 | 90µs / 40µs / 62µs |
| 同上：`DUMP` | 370ms |

数组按下标切片的开销只和切片长度有关，和位置无关。对象没有任何按范围取字段的办法：`OBJKEYS` 和通配符的开销都随对象宽度线性增长。
5 万个短键名的 `OBJKEYS` 服务端耗时：RedisJSON 与 valkey-json 4–5ms，Dragonfly 约 9ms。

### 其他

- **FPHA**（8.x 的 `JSON.SET … FPHA FP32`，同质浮点数组的压缩存储）：读出来是展宽后的值（`0.10000000149011612`）。
  按路径写其中任何一个元素，整个数组都会悄悄退出压缩存储（实测 4136 → 16024 字节），整份写回也一样。
  没有任何命令能看出一个数组是不是 FPHA 存储。
- Lua 脚本里四家都能调 JSON 命令；`JSON.GET … INDENT/NEWLINE/SPACE` 四家都支持。

## 路径

命令以 `commands/redis.rs` 的 `redis_json_*` 为准，前端封装在 `src/api/redis.ts` 的 JSON 一节。

- **路径只在后端拼。** IPC 传的是段数组（`json::JsonSegment`）：`{ name: <base64 字节> }` 或 `{ index: n }`，`[]` 是根。
  拼接只有 `json::json_path` 一份，读写所有命令都用它；名字按原始字节发，不要求是 UTF-8（valkey-json 接受非 UTF-8 的字段名）。
  下标 `[n]`，数组切片 `P[a:b]` 由 `slice_path` 拼。
- **引号里不转义任何字符**，按名字选引号（`json::name_quote`）：

  | 名字 | 写法 |
  |---|---|
  | 没有 `'`（也没有 `\`） | `$['…']`，原样 |
  | 有 `'`，没有 `"`、`\`、控制字符 | `$["…"]`，原样 |
  | 有 `\`；`'` 与 `"` 都有；有 `'` 又有控制字符；首尾是空白 | 拼不得 |

  拼不得的节点「无法按路径访问」：窗口里这一格直接是 `unaddressable`，以它为（或经过它的）目标的请求报
  `redis.json_path_unaddressable`，什么都不发；经父节点的文本读写（见「文本」）。理由见「路径方言」：转义在 Stack 7.2 上
  读写解释不一致，双引号里的控制字符在 valkey-json 上静默读空。
- **首尾是空白的名字拼不得**（`json::trimmed_by_parsers`，判据 `char::is_whitespace`）：拼出的路径在 RedisJSON 与 Dragonfly 上
  会被修剪成另一个名字，读到（写到）别的字段，而且不报错。判据以实测为准：「路径方言」里测到的修剪字符全在 `char::is_whitespace` 里，
  它只多出 U+0085、U+2028、U+2029（Dragonfly 拒绝、别家读对），多挡三个字符，换一条不用逐字维护的规则。零宽与格式字符不在判据里。
- 拼法之外**由服务端的回复判断**，不预测：路径被以错误拒绝（valkey-json 是 `JSON.TYPE` 回 nil、其余报错），这个节点就是「无法按路径访问」。
- 这些拼不得的规则有代价：Redis 8 上本来读写都对的「带 `\`」「以制表符结尾」这类名字，也走「无法按路径访问」。
- **面包屑与「复制路径」的文本也由后端给**（`redis_json_display_path`，纯函数，不连服务端）：名字是 ASCII 标识符写 `.name`，
  否则写 `['…']`（转义 `\` 与 `'`），下标 `[n]`，根 `$`。它只给人看、给人复制，**不拿它发命令**；非 UTF-8 的字节显示成 U+FFFD。

e2e（`tests/redis_json.rs`）：字段名矩阵（各种字符、首尾空白、零宽字符，带单引号的名字配上转义写法的同名诱饵，诱饵的种类与大小都不同）
在四家上逐个读一遍、逐个写一个哨兵值再整份比对：读到的就是它自己的值，写只改了它自己，否则就是看得出来的拒绝。

## 读

五个命令：`redis_json_node`（单个节点）、`redis_json_object_keys`（字段名单）、`redis_json_object_window`（对象的一窗）、
`redis_json_array_window`（数组的一窗）、`redis_get_full_value` 的 `json` 变体（字符串的完整值，见「大字符串」）。
返回形状以 `json.rs` 的 `JsonEntry`、`JsonValue`、`JsonObjectKeys`、`JsonArrayWindow` 为准，`ipc.ts` 手工镜像。

**读路径不用 `MULTI`，也不用脚本**：只读 ACL 用户两样都没有，而只读账号正是最常见的「看一眼生产数据」的人。
所以每个请求都是一到两批普通 pipeline，同一批里的命令之间、两批之间文档都可能被改，下面的口径都是为这个定的。
集群下全部是单 key 命令，`PipelineTarget::Key`。

### 定位符是名字，不是位置

展开对象时先 `JSON.OBJKEYS` 拿到全部字段名，前端保存这份名单、虚拟化渲染，滚到哪里就按名字取那一窗的明细
（`namesBase64`，一窗最多 `json::WINDOW_LIMIT` 个，超了报 `redis.invalid_command`）。

**不把 `OBJKEYS` 和 `JSON.TYPE P.*` 这类通配结果按位置配对。** 两条命令之间如果有并发增删，结果会错位，
而且看不出来——字段 A 会显示成字段 B 的类型和值。要配得准就得放进 `MULTI`，只读 ACL 用户没有。

数组的定位符就是下标：一窗是一条切片 `P[start:start+count]`（`count` 同样最多 `WINDOW_LIMIT`），切片的结果按位置读。

### 两批

| 请求 | 第一批 | 第二批 |
|---|---|---|
| 单个节点 | `TYPE key`；目标的 `JSON.TYPE`、`OBJLEN`、`ARRLEN`、`STRLEN` | 标量：`TYPE key`、`JSON.GET` |
| 对象的一窗 | `TYPE key`；父节点的 `JSON.TYPE`；每个名字四条（同上） | 标量逐个 `JSON.GET` |
| 数组的一窗 | `TYPE key`；父节点的 `JSON.TYPE`、`ARRLEN`；四条切片 | 标量按下标逐个 `JSON.GET` |
| 字段名单 | `TYPE key`；目标的 `JSON.TYPE`、`OBJLEN` | 列出时：`TYPE key`、`JSON.TYPE`、`JSON.OBJKEYS` |
| 字符串的完整值 | `TYPE key`；目标的 `JSON.TYPE` | `TYPE key`、`JSON.GET` |

- **每一批的第一格都是 `TYPE key`**（`json::Batch`）。key 不在了或不再是 JSON，整个请求报 `redis.json_key_changed`，
  查看器发出 `vanished`，由 `KeyTab` 重取元信息。这样就不用去解析各家三种「类型不对」的错误文本。
- **任何一格 `NOPERM` 都是权限问题**，整个请求报 `redis.permission_denied`，不当成「这条路径用不了」。
- **被以错误拒绝的格子不直接定成「无法按路径访问」。** key 在同一个 pipeline 中途被换成别的类型时，后面每一格都是 `WRONGTYPE`，
  和路径被拒长得一样。所以被拒的格子是待定的，一定会让下一批带上 `TYPE key` 复核：key 不是 JSON 了就是 `redis.json_key_changed`。
  第二批里的 `GET` 被拒、以单个路径为目标的请求被拒（字段名单、窗口的父节点、完整值），同样补发一批 `TYPE key` 再定论。
- 第二批只在有标量要取、或者第一批有待定的格子时才发。容器在第一批就有定论（种类与长度），不取值。
- 以单个路径为目标的请求（单个节点、字段名单、窗口的父节点、完整值）：目标不在是 `redis.json_path_missing`，
  种类不对是 `redis.json_node_changed`，路径被拒是 `redis.json_path_unaddressable`。单个节点的目标不在是 `missing` 这一格，不是错误。

### 一格的结论

窗口里每一格是 `JsonEntry`：`ok`、`missing`、`stale`、`unaddressable`。第一批读完的去向在 `json::classify`，第二批在 `json::read_fetched`：

| 情形 | 结论 |
|---|---|
| `JSON.TYPE` 回 `[]` | `missing` |
| `JSON.TYPE` 匹配了多处 | `unaddressable` |
| `JSON.TYPE` 被以错误拒绝，或回 nil（Dragonfly、valkey-json 拒绝路径的形状，也是 key 恰好在这一批中途被删、被换了类型的形状） | 待定：下一批的 `TYPE key` 说 key 还是 JSON，就是 `unaddressable` |
| 对象 / 数组：对应的长度命令回 `[n]` | `ok`，带长度，不取值 |
| 字符串：`STRLEN` 超过 `values::MEMBER_VALUE_LIMIT` | `ok`，`value` 为空，不取值 |
| `JSON.TYPE` 说的种类，对应的长度命令却回 `[nil]`；切片的长度那一位已经没有了 | `stale`：两条命令之间换了种类，或数组变短了 |
| `JSON.TYPE` 说有，对应的长度命令却没有匹配、被拒（这条命令认不了这条路径，或两条命令之间没了） | 待定，同 nil |
| 标量：第二批 `GET` 回的是容器 | `stale`：不把容器的原文当值显示 |
| 标量：第二批 `GET` 回 `[]` | `missing` |
| 标量：第二批 `GET` 被以错误拒绝 | `unaddressable`，先补发一批 `TYPE key` 复核 |
| 标量：第二批 `GET` 回标量 | `ok`，种类与值都出自这一条回复 |

**标量的种类以 `GET` 回来的字面量为准，`JSON.TYPE` 只分容器与标量。** Dragonfly 把超出 i64 的整数报成 string、
`STRLEN` 是它的位数，`GET` 回来却是数字字面量——按字面量就是数字，不是过期。也因此标量之间换了种类、字符串换了长度都不算过期：
显示的种类、值、字节数都出自第二批的同一条回复，彼此一致，不会错配。界面不区分 integer 与 number。

### 宽对象

JSON 对象在服务端没有任何分页或按名称匹配的办法，`OBJKEYS` 的开销随宽度线性增长，所以列名单之前先看 `OBJLEN`（`json::keys_plan`）：

| 字段数 | 结果 |
|---|---|
| ≤ `OBJECT_KEYS_DEFAULT_LIMIT`（5 万） | 直接列出（`listed`） |
| 超过它，≤ `OBJECT_KEYS_FORCE_LIMIT`（20 万） | `tooWide`，`canForce`：带 `force` 再请求一次才列 |
| 超过硬门槛 | `tooWide`，不能 `force` |

- **5 万**：默认动作不该出现在用户的 slowlog 里。`OBJKEYS` 每个键约 90ns（短键名），5 万个约 4.5ms，离 slowlog 的默认阈值 10ms
  还有约 2 倍余量，留给更长的键名和更慢的机器。
- **20 万**：「仍然列出」是显式请求，比照「加载完整值」：20 万个键时服务端 18ms；20 万个 7 字节的名字按 `RedisText` 过 IPC 约 10 MB，
  和 `FULL_VALUE_LIMIT` 注释里「base64 后约 11 MB 还能接受」是同一个量级。
- **取回之后按过 IPC 的载荷复核**（`listed_names`）：名单序列化后的字节数超过 `OBJECT_KEYS_PAYLOAD_LIMIT`（12 MiB）就整份拒绝
  （`redis.json_keys_too_large`，`limitMib` 是这个上限）。数量管不住字节（20 万个 1 KB 的名字就是 200 MB），原始字节也管不住载荷：
  每个名字套着 `RedisText` 的外壳（约 44 字节），非 UTF-8 的名字走 base64（多三分之一），控制字符在 JSON 里转义成 `\u0001`（6 倍）。
  所以逐个按 `serde_json` 实际写出的字节数累加，超了就停。12 MiB 让 20 万个 18 字节以内的名字能「仍然列出」。
  字段名是定位符，**不能截断**（`text_from_bytes`），只能整份拒绝。
- 门槛是后端常量，前端只按返回的状态出入口。`listed` 的 `len` 是名单本身的长度，和展开前 `OBJLEN` 报的数可能不同。
- 列名单的第二批带上目标的 `JSON.TYPE`：valkey-json 与 Dragonfly 对非对象的 `OBJKEYS` 回 `[[]]`，和空对象长得一样。

e2e 看服务端 `INFO commandstats` 里 `json.objkeys` 的调用次数（不看结果）：超过默认门槛不发、`force` 时发一次、超过硬门槛 `force` 也不发；
原始字节都是 2.5 MB 的两份名单，普通字符的列出、控制字符的（载荷约 15 MB）被拒。

### 值的文本保真

- `JSON.GET` 回来的 `[…]` 用 `serde_json` 的 `RawValue` 切开（`raw_value` feature），**不经过任何数值转换**；
  数字以字面量原文过 IPC（`JsonValue::Number.literal`），前端原样显示。
- valkey-json 的回复可以不是合法 UTF-8，而 `serde_json` 只吃 UTF-8：切之前把非法字节逐个换成等长的 `?`，按偏移回到原始字节上取
  （`split_matches`）。非法字节只可能在字符串里，换掉不改变结构。
- 字符串由后端解掉 JSON 转义成字节（`decode_string`），再给 `RedisText`：UTF-8 给 `text`，否则给 `base64`（前端只读）。

### 大字符串

JSON 字符串没有范围读取。第一批已经拿到 `STRLEN`，超过 `values::MEMBER_VALUE_LIMIT` 的字符串第二批不取，`value` 为空，
由「加载完整值」走 `redis_get_full_value` 的 `json` 变体（`ValueRef::Json`：key + 路径段，见 [ipc-contract](ipc-contract.md)「完整值重取」）。

- 两批：先确认目标还是字符串，再 `GET`。一条 `GET` 直接发，目标若已被换成一棵大树就会整棵搬回来。
- `GET` 搬回整个值再在本地截，上限 `FULL_VALUE_LIMIT`，截断契约照旧（`totalBytes` 非空即只读）。同 Hash 字段与 List 元素的重取，
  上限只保护 IPC，不保护网络，所以只服务显式请求。
- 目标已不是字符串报 `redis.json_node_changed`，不回空值（Dragonfly 的大整数第一批说是 string，`GET` 回来是数字，也是这个错误）。

## 文本

「以文本打开 / 编辑」读写的是一个节点（根或子树）的 JSON 原文：预检 `redis_json_text_budget`、读 `redis_json_get_text`、
写 `redis_json_set`（见「写」）。树上任何节点都能「以文本编辑」，文本视图就是对根节点做这件事；
按路径够不到的字段（「无法按路径访问」）经它最近的可寻址祖先的文本读写，不另开读写路径。

### 默认视图

`get_key_meta` 用已经取到的 `MEMORY USAGE` 算 `KeyMeta.json` 的 `defaultView` 与 `text`（`models::JsonMeta::new`），
不多发命令：`memory` 拿得到且不超过 `DEFAULT_VALUE_LIMIT` 用文本，否则（含 `MEMORY` 被挡、改名）用树。
默认视图每打开一次 key 就执行一次，门槛与 STRING 自动打开时搬运的预算相同，不拿「加载完整值」的上限当默认值；
大小拿不到时宁可多点一下，也不在一份大文档上整份 `GET`。

### 大小上限：两道检查

上限同「加载完整值」：`FULL_VALUE_LIMIT`。**JSON 文本不截断**：截断后的 JSON 不是 JSON，没有「显示前 N」的意义，超限就拒绝。
内存和文本大小只是近似关系（见「内存与文本」），所以分两道：

- **发 `GET` 之前**（`JsonTextBudget`，`from_memory`）：根用 `MEMORY USAGE`（与元信息是同一个数），子树用 `JSON.DEBUG MEMORY key P`。
  内存超过上限就 `blocked`，前端置灰入口、不发 `GET`。拿不到（被挡、改名、出错、回 0）是 `null`，不置灰。
  这一道偏保守，用处是不白搬一次大文档；内存比文本大的文档可能文本放得下也被挡住，代价只是改用树。
  预检里内存那一格被 ACL 挡掉不让请求失败（Stack 7.2 与 Dragonfly 上 `JSON.DEBUG` 都要单独授权）；路径不在、被拒、key 变了的口径同读路径。
- **取回之后**（`get_text`）：按文本字节复核，超过上限报 `redis.json_text_too_large`，不发给前端。这一道才是权威的。
  e2e：50 万个浮点数的数组，文本约 8.9 MB；Redis 8 的内存约 4.2 MB、Dragonfly 约 8.1 MB，预检放行，靠这一道挡住；
  Stack 7.2 与 valkey-json 的内存比文本大，预检就挡住了。

`get_text` 发 `JSON.GET key P`，从 `[…]` 里切出唯一一项（`split_matches`）：服务端的紧凑形式，不经任何转换。
含非 UTF-8 的字符串（valkey-json）时给 base64，前端只读。排版由前端做（只动空白），不依赖服务端格式化。

## 写

四个写命令：`redis_json_set(path, input)`（`path` 为空是整份写回根路径，其余是按路径修改一个节点）、
`redis_json_add_field(path, nameBase64, input)`（在对象下新增字段）、`redis_json_array_insert(path, index, input)`（插入或追加数组元素）、
`redis_json_delete(path)`（删除一个节点）。只读会话由 `writable_runtime` 拦（命令名是要发的那条），见 [sessions](sessions.md)「只读属于会话」。
集群下写命令与回读都是 `PipelineTarget::Key`，脚本带 `KEYS[1]`。

### 写入的文本

值先过 `json_input::encode`，没过就什么都不发（e2e 看服务端 `INFO commandstats` 里 `JSON.SET` 与 `EVAL` 的调用次数）：

- **`{ kind: 'json' }`：校验通过后原样发送用户的字节，不重新序列化**——数字字面量、键序、空白都是用户写的那样，
  大整数、`1.0`、`-0.0` 从读到写原样往返（e2e：`get_text` 取回、原样写回，`JSON.GET` 的原文一个字节不变）。
  - 必须正好是一个 JSON 值（RFC 8259）：空串、尾部多余的内容、单引号、尾逗号……都是 `syntax`。
  - 任何层级都不能有重复键（`duplicateKey`）：各家保留的不是同一个，写进去的就不是用户看到的。键解掉转义后比较，
    `"a"` 与 `"\u0061"` 是同一个键，和服务端一样。
  - **位置**：`line` 从 1 起，按 `\n` 分行；`column` 是**行内的 UTF-8 字节序号**，从 1 起（与 serde_json 的 column 同一口径），
    前端换算成编辑器的列；重复键指向它第二次出现的开引号。
  - 校验自己扫一遍（`json_input::validate`），不借 `serde_json`：要知道重复键第二次出现的位置，而且嵌套不设上限——
    服务端各有各的深度限制，由它们报；扫描是迭代的，很深的输入也不会撑爆栈。
- **`{ kind: 'string' }`**：字符串内容由后端编码成 JSON 字符串字面量；内容不是 UTF-8 报 `notUtf8`，JSON 字符串装不下它。

### 根路径写回走脚本

`path` 为空一律走 `json::ROOT_WRITE_SCRIPT`，四家都用：

1. `TYPE` 必须是 `ReJSON-RL`，否则回 0、什么都不写，报 `redis.json_key_changed`（key 不在了也是）；
2. `PTTL` → `JSON.SET key $ v` → 原来有 TTL 就 `PEXPIRE` 写回。条件是 `PTTL >= 0`：回 0 是「还没过期、剩不到 1 毫秒」，
   这时不写回，清掉 TTL 的实现上 key 就成了永不过期；`PEXPIRE key 0` 等于按时过期。

valkey-json 与 Dragonfly 的根路径 `JSON.SET` 会清掉 TTL，Dragonfly 还会把一个 STRING 直接覆盖成 JSON；脚本在四家上都对
（e2e：TTL 保留，没 TTL 的不会多出一个，STRING 与不存在的 key 原样不动）。**不按实现区分**根路径写入保不保留 TTL，见「不做」。

- 按能力 `scripting` 走，同 [capabilities](capabilities.md)「STRING 保存」的口径：不可用时拒绝，报 `redis.json_root_write_unavailable`，
  `cause` 是 `scripting` 的能力错误；**绝不退回裸的根路径 `JSON.SET`**。脚本被以「不认识」拒绝时运行时降级（`capabilities::guard`）。
  树上的按路径写不受影响。
- 脚本里的 `JSON.SET` 拒绝了这个值（各家的嵌套深度限制等）：脚本已经确认过 key，报 `redis.json_not_written`，`detail` 是服务端原话。
- 整份写回和 STRING 保存一样没有并发保护：两次打开之间别处的修改会被覆盖（[backlog](../backlog.md)「STRING 保存缺并发保护」）。

### 按路径，带条件

| 动作 | 命令 | 写进去 | 没写进去 | 回读时的要求 |
|---|---|---|---|---|
| 修改节点的值（`set_value`） | `JSON.SET key P v XX` | `OK` | nil、错误 | 父节点在、目标在 |
| 新增字段（`add_field`） | `JSON.SET key P['name'] v NX` | `OK` | nil、错误 | 父节点在且是对象、名字不在 |
| 插入 / 追加数组元素（`insert_array_item`） | `JSON.ARRINSERT key P index v` / `JSON.ARRAPPEND key P v` | `[新长度]` | `[nil]`、`[]`、错误 | `P` 在且是数组 |
| 删除节点（`delete_node`） | `JSON.DEL key P` | 删除数（≥ 1） | 0、错误 | 父节点在、目标在 |

- **nil、0、`[nil]` 一律报成「没有写入」，绝不当成功。** 原因靠回读判，见「回读判因」。
- 子路径写四家都保留 key 的 TTL（实测：`SET`、`NX` 新增、`ARRINSERT`、`ARRAPPEND`、`DEL` 之后 TTL 都在），直接发，不用脚本。
- 路径与读用同一份拼法（`json_path`），拼不得的名字什么都不发（见「路径」）。值先过「写入的文本」的校验，没过什么都不发。
- **新增的名字不能有 `/`、`~`**（`json::creatable`），报 `redis.json_path_unaddressable`、什么都不发：valkey-json 新建成员时把名字当
  JSON Pointer 解释——`$['x/y']` 建出 `{"x":{"y":…}}`、`$['~1']` 建出 `"/"`、`$['~']` 回 OK 却什么都没写，还会改掉已有的同名字段，都不报错。
  实测（全部 BMP 码点放在名字开头、中间、结尾，在根与子对象下各新建一遍，配上同名诱饵）：另外三家新建都对，valkey-json 只错在含 `/`、`~` 的名字上；
  修改、删除、读取已有的这种字段四家都对。规则对四家一样，这类字段经父节点的文本新增。
- **插入的下标只收 `0 ≤ index`**，`null` 是追加；负数、不是整数、超出 i64 报 `redis.invalid_command`。服务端把负数当成从末尾数，
  那不是界面上的「在这一项之前」。下标越过末尾（别处把数组改短了）各家都报错（`ERR index out of bounds`、`OUTOFBOUNDARIES …`、
  `ERR index out of range`），回读判不出原因，报 `redis.json_not_written` 带原话。
- **按下标的写没有并发保护**：写的是服务端此刻在这个下标上的那一项。别处在前面增删过元素，删除、修改、插入就会落到
  界面上看到的那一项的邻居上，命令照样成功。不加比对：原子的比对要靠脚本（`scripting` 未必可用），先读再写又仍有窗口；
  界面在写后重取受影响的区间，让结果如实显示（[frontend/json-viewer](../frontend/json-viewer.md)「写后的刷新」）。
  对象按名字定位，没有这个问题。
- **不删根**：`path` 为空报 `redis.invalid_command`。删根就是删 key，走现有的删除入口。
- 写命令走 pipeline（开了 `ignore_errors`）：服务端的错误回复是那一格，与断线、超时分得开——后者结果不明，
  原样报 `redis.command_failed`，不当成「没写进去」。`NOPERM` 直接报权限错误。

没写进去时各家的回复（RESP2）：

| 情形 | Redis 8.12 / Stack 7.2 | valkey-json | Dragonfly |
|---|---|---|---|
| `NX`：名字已在 | nil | nil | nil |
| `NX`：父节点不在 | nil | `NONEXISTENT JSON path does not exist` | `ERR syntax error` |
| `NX`：父节点是数组或标量 | nil | `ERROR Cannot insert a member into a non-object value` | `ERR syntax error` |
| `ARRINSERT` / `ARRAPPEND`：目标不是数组 / 不在 | `[nil]` / `[]` | 同左 | 同左 |
| `ARRINSERT`：下标越过末尾 | `ERR index out of bounds` | `OUTOFBOUNDARIES Array index is out of bounds` | `ERR index out of range` |
| `DEL`：目标不在 | 0 | 0；数组下标越界报 `OUTOFBOUNDARIES …` | 0 |
| key 不在（`NX` / `ARRINSERT` / `DEL`） | `ERR new objects must be created at the root` / `ERR could not perform …` / 0 | `SYNTAXERR A new Valkey key's path must be root` / `NONEXISTENT …` / 0 | `ERR no such key` / 同左 / 0 |
| key 是 STRING | `Existing key has wrong Redis type` | `WRONGTYPE …` | `WRONGTYPE …`；**`DEL` 回 0** |

### 回读判因

写命令没写进去时，`json::explain_write_failure` 补发一批：`TYPE key`，加上这次写入对各条路径的要求（`Expect`：在、在且是某个种类、不在）
对应的 `JSON.TYPE`。依次：

| 回读 | 结论 |
|---|---|
| `TYPE key` 不是 JSON | `redis.json_key_changed` |
| 某条路径的 `JSON.TYPE` 被拒（Dragonfly 的错误、valkey-json 的 nil） | `redis.json_path_unaddressable` |
| 要求在的路径是 `[]` | `redis.json_path_missing` |
| 要求是某个种类的换了种类（新增字段的父节点不再是对象、插入的目标不再是数组） | `redis.json_node_changed` |
| 要求不在的在（新增的名字已被占用） | `redis.json_path_exists` |
| 都对得上 | `redis.json_not_written`，`detail` 是写命令的原始回复 |

**只用来措辞，不重试，也不解析各家的错误文本**：同一个原因各家的回复五花八门（上表）。判不出原因的落在 `json_not_written`，
例如插入的下标越过了末尾、写进去的值超过了服务端的嵌套深度限制。判据不认识具体的写命令，调用方传各条路径的要求。

e2e（`tests/redis_json.rs`）：四种写之后 TTL 都在；新增与插入的大整数、`1.0`、`-0.0` 与服务端自己 `JSON.SET` 存下的字面量一致；
上面每一种「没写进去」判成对的 code，文档不变；只读会话的写在后端就被拦下（服务端的 `JSON.SET` / `ARRINSERT` / `ARRAPPEND` / `DEL`
调用次数不变）；字段名矩阵逐个删除再新增，整份比对，只动了目标字段，否则是看得出来的拒绝。

## 查询

`redis_json_query(jsonPath)`：用户手输的 JSONPath，原样发 `JSON.GET key <jsonPath>`（`json::query`），一批两格：`TYPE key`，再是这条 `GET`。

- **用户输的原样发，不改写、不拦截**：不套「路径」里的拼法，也不挡首尾空白之类的名字——那些规则管的是程序拼的路径，
  同 `escapeGlob`「程序拼的转义，用户输的原样」。**不保证跨实现语义一致**：同一条路径在四家上可能意思不同（见下表与「路径方言」：
  转义在 Stack 7.2 上读写解释不一致，Dragonfly 修剪首尾空白，valkey-json 的双引号串按 JSON 解释……）。
- **结果就是服务端的原文**，不解析、不重排：`$` 开头的路径回「每个匹配一项」的数组，旧式路径（`.a`）回值本身。
  RedisJSON 不返回每个匹配项的路径，结果对不回树上的节点，所以**只读**，前端在只读的编辑器里显示。
- 是展示用的文本，超过 `FULL_VALUE_LIMIT` 就截断（`totalBytes` 非空），非 UTF-8 给 base64。同「加载完整值」，上限只保护 IPC、不保护网络，
  `GET` 照样把整个结果搬回来。
- `TYPE key` 不是 JSON 报 `redis.json_key_changed`；服务端以错误拒绝（语法错误、旧式路径不存在……）报 `redis.command_failed`，
  `detail` 是服务端原文。
- **空串不发**，报 `redis.invalid_command`：它在 RedisJSON 上是语法错误，在 valkey-json 与 Dragonfly 上却是整份文档，各家意思不同。
  只有空白的照样发，那是用户写的。
- 走 `session_runtime`：查询是读，只读会话与只读 ACL 用户都能用。集群下 `PipelineTarget::Key`。

各家的回复（RESP2，文档 `{"a":{"x":1},"b":[{"x":2},{"x":"three"}],"n":1.0}`）：

| 路径 | Redis 8.12 / Stack 7.2 | valkey-json | Dragonfly |
|---|---|---|---|
| `$.a` | `[{"x":1}]` | 同左 | 同左 |
| `$..x`（多处匹配） | `[1,2,"three"]` | 同左 | 同左 |
| `.a`、`.`（旧式） | 值本身：`{"x":1}`、整份文档 | 同左 | 同左 |
| `$.nope` | `[]` | `[]` | `[]` |
| `.nope` | `ERR Path … does not exist` | `NONEXISTENT JSON path does not exist` | `ERR invalid JSON path` |
| `$[`（语法错误） | 解析器的报错，带位置 | `SYNTAXERR Expression token cannot be empty` | `ERR syntax error` |
| `..` | 语法错误 | **整份文档** | `ERR syntax error` |
| 空串 | 语法错误 | **整份文档** | **整份文档** |

e2e（`tests/redis_json.rs`）：`$.a`、`$..x`、`$.b[*].x`、`.a`、`.`、`$`、`$.nope` 的结果与直接发同一条 `JSON.GET` 逐字节一致，
可写会话、只读会话、只读 ACL 用户都能查；语法错误与旧式路径不存在报 `command_failed` 带原文；9 MiB 的结果截断并带 `totalBytes`；
valkey-json 上的非 UTF-8 结果给 base64；key 被换成 STRING、被删报 `json_key_changed`；空串报 `invalid_command`。

## 错误

code 在 `error_codes.rs`，`ipc.ts` 的 `ErrorArgsByCode` 镜像：

| code | args | 何时 |
|---|---|---|
| `redis.json_key_changed` | — | 任何一批的 `TYPE key` 说 key 已不存在或已不是 JSON；根路径写回脚本回 0。前端据此发 `vanished` |
| `redis.json_path_missing` | — | 以单个路径为目标的请求，目标或窗口的父路径已不存在；写入的回读说要求还在的路径不在了 |
| `redis.json_node_changed` | — | 路径还在，但节点已不是要求的种类：展开的对象变成了数组、完整值的目标不再是字符串、新增字段的父节点不再是对象、插入的目标不再是数组 |
| `redis.json_path_unaddressable` | — | 以单个路径为目标的请求，路径被服务端拒绝（复核过 key 还是 JSON），或路径上有拼不得的名字（`name_quote`） |
| `redis.json_keys_too_large` | `limitMib` | 字段名单过 IPC 的载荷超过 `OBJECT_KEYS_PAYLOAD_LIMIT` |
| `redis.json_path_exists` | — | 新增字段时名字已被占用（`NX` 没写进去，回读看到目标已在） |
| `redis.json_text_too_large` | `limitMib` | 节点的文本超过 `FULL_VALUE_LIMIT`，不发给前端 |
| `redis.json_invalid` | `reason`（`syntax` / `duplicateKey` / `notUtf8`）、`line`、`column`、`name` | 要写入的值校验不过，口径见「写入的文本」 |
| `redis.json_not_written` | — | 服务端没写进去，回读也判不出原因；`detail` 是服务端的原始回复 |
| `redis.json_root_write_unavailable` | — | `scripting` 不可用，不能整份写回根路径；`cause` 是能力错误 |

窗口里的单格不报这些错，用 `JsonEntry` 的 `missing` / `stale` / `unaddressable` 表达。

## 不做

- **前端拼 JSONPath。** 一份规则写在两处，迟早不一致；路径方言的坑全在拼接上。
- **读路径用 `MULTI` 或脚本。** 只读 ACL 用户这两样都没有。
- **按位置配对 `OBJKEYS` 与通配结果**，见「定位符是名字，不是位置」。
- **用 `JSON.parse` 往返处理值**：精度、键序、重复键都会被改。后端也不把数字转成数值。
- **依赖服务端格式化（`JSON.GET … INDENT`）排版。** 子树的结果外面包着一层数组，要剥掉再整体减一级缩进；
  改用旧式路径又是另一套方言。
- **按 Dragonfly 的字符集预测哪些名字认不了。** 那是第二份实现，而且它的规则只测出了个大概（中文可以，emoji 不行）；
  服务端以错误拒绝的，由回复判断。「路径」里拼不得的名字是例外：那里服务端不拒绝，而是读错写错，回复不能当证据。
- **在路径里转义**（`\'`、`\\`），或者换引号、换写法去「救」拼不得的名字。转义在 Stack 7.2 上读写解释不一致（「路径方言」），
  按实现选写法就是第二份拼接规则。这类节点走「无法按路径访问」，经父节点的文本读写。
- **多路径 `JSON.GET`**（读路径与查询都不支持）。回复是以路径为键的对象，各家的键序不一样（实测 Redis 8 回 `{"$.n":…,"$.a":…}`，
  别家按参数顺序），还多一层解析；分开发 pipeline 就够了。
- **把查询结果对回树上的节点，或在结果上编辑。** RedisJSON 不返回每个匹配项的路径，对回去只能靠猜；查询结果只读。
- **改写或拦截用户手输的 JSONPath**（套「路径」的拼法、挡首尾空白）。那些规则管程序拼的路径；用户写什么就发什么，各家怎么解释见「查询」。
- **为不支持切片的服务端准备逐下标的退路。** 四家都支持 `P[a:b]`；不支持的服务端会以错误拒绝切片，
  报 `redis.command_failed`（`detail` 是服务端原文），不会静默读空。没有服务端能验证的退路不写。
- **按实现判断根路径写回保不保留 TTL**（只在 valkey-json 与 Dragonfly 上走脚本）。脚本在每家上都对，判断只会多一份要维护的登记，
  而且 Dragonfly 把 STRING 覆盖成 JSON 那一条，不走脚本也挡不住。
- **用 `JSON.MERGE` 做保存或新增。** 它的 `null` 表示删除字段，语义和「替换」不同：用户写进去的 `null` 会把字段删掉；也没有 `NX` 那样的「已在就不写」。
- **多处匹配的写入**（JSONPath 一次改多处）：结果对不回树上的节点，用户看不到自己改了什么。写命令的路径都是 `json_path` 拼出的单个节点。
- **字段改名。** 服务端没有原生命令，只能靠脚本（取旧值 → `NX` 写新名 → 删旧名），而且改名后字段会移到对象末尾（Dragonfly 上留在字典序的位置）。
  见 [backlog](../backlog.md)「JSON 字段不能直接改名」。
- **给查看器登记能力项**（`json`）。key 能以 `ReJSON-RL` 存在，模块就已经加载；JSON 命令被改名或被 ACL 挡住时，
  读写得到的是看得出来的失败（无法按路径访问、没有写入、权限错误），不会静默做错事——按 [capabilities](capabilities.md)
  「三态与 `usable`」的判据用不着能力项。能力项随第一个需要它的功能登记：新建 JSON key，那时服务端可能根本没装模块
  （[backlog](../backlog.md)「新建 Key 不能建 JSON」）。
- **探测 FPHA 存储，或在写之前提醒。** 按路径写一个元素、整份写回，都会让 FPHA 数组悄悄退出压缩存储（「其他」），
  而没有命令能直接看出一个数组是不是 FPHA；拿 `JSON.DEBUG MEMORY` 和元素数相除去猜，会在别的数组上猜错。
- **跨实现克隆时按文本重建**（`JSON.GET` 再 `JSON.SET`）。克隆只走原生快照，跨实现的 `RESTORE` 被拒就如实报
  `redis.key_incompatible`，见 [key-write](key-write.md)「不做」；按文本重建要经过各家不同的数字存储、键序与重复键处理（「行为」），
  建出来的不是同一份数据。
- **截断 JSON 文本。** 截断后不是 JSON，超过上限就整份拒绝。
- **重新序列化用户的文本再发。** 数字会经过一次解析与格式化，精度、`1.0` 与 `-0.0` 的写法都可能变；校验只读不改，发出去的是用户的原字节。
- **按错误文本判断写入为什么没生效。** 各家的错误文本不一样，同一句话在不同家意思也不同（valkey-json 对不存在的 key 回 `SYNTAXERR`）；
  回读是同一套判据。
- **写入失败后重试，或自动换一种写法重做。** 回读只用来措辞；用户点的是保存，换一种方式悄悄执行不是他确认过的东西。

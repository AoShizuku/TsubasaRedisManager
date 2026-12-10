# JSON

覆盖：`src-tauri/src/services/json.rs`、`src-tauri/src/services/values.rs`（`ValueRef::Json`）、`src-tauri/src/commands/redis.rs`（`redis_json_*`）、`src-tauri/tests/redis_json.rs`（只读的树）

JSON key 的 `TYPE` 是 `ReJSON-RL`，类型 id 是 `json`；类型识别与元信息头见 [ipc-contract](ipc-contract.md)「类型识别」。
这里是查看器的读路径：只读的树。它有自己的分页语义——定位符是**路径**，对象按字段名、数组按下标——
和别的五种类型都不一样（[ipc-contract](ipc-contract.md)「参数形状按分页语义」）。

四种服务端的路径方言、回复形状、对 ACL 的归类都不一样。下面每一条都是对着真服务端测出来的，
读路径上的那些在 `tests/redis_json.rs` 里有断言。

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
| `NX` / `XX` 不满足 | nil | nil | nil | nil |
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
| 跨实现 `DUMP` / `RESTORE` | 拒绝 | 拒绝 | 拒绝 | 拒绝 |

`JSON.GET` 回的文本就是服务端自己存的值：只要后续不经过 JavaScript 数值，大整数、`1.0`、`-0.0` 都不会变
（各家存成什么见上表）。只读 ACL 用户要连得上还得有 `PING`（建连要发，它在 `@connection` 里，不在 `@read` 里）。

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

字段名按「括号 + 单引号，只转义 `\` 和 `'`，其余字节原样放」拼路径（`$['a.b']`）。读取测过：
U+0000–U+FFFF 的全部码点（除代理项），加上 U+E0000–E007F、U+E0100–E01EF、U+1D173–1D17A、U+1BCA0–1BCA3 这些格式字符与
U+1F600、U+10FFFD，每个放在名字的开头、中间、结尾，配上修剪后的同名字段，四家逐个 `GET`，看读到的是不是它自己的值：

| 服务端 | 读 |
|---|---|
| Redis 8.12 | 全部可读，**除了以 U+0020 开头的名字**：开头的空格被修剪掉，`$[' ab']` 读到的是 `ab`。别的空白、零宽与格式字符在哪个位置都读对 |
| Stack 7.2 | 同 Redis 8.12；另外名字里有 `'` 时只有 `JSON.TYPE` 与 `JSON.GET` 正常，**长度命令与 `OBJKEYS` 一律回 `[]`**，路径往下的子节点也一样 |
| valkey-json | 全部可读，除了含 NUL 与以 `\` 结尾的名字：`JSON.TYPE` 回 nil，其余命令报 `SYNTAXERR Invalid JSON path`。没有修剪 |
| Dragonfly | ASCII 里只认字母、数字、`-`、`.`、`_`，中文这类非 ASCII 可以、emoji 不行，别的一律 `ERR syntax error`（测过的码点里约 1.45 万个）；**首尾的 U+0009–000D、U+0020、U+00A0、U+1680、U+2000–200A、U+202F、U+205F、U+3000 被修剪掉**，`$['ab\t']` 读到的是 `ab`。U+0085、U+2028、U+2029 与零宽、格式字符（U+FEFF、U+200B、U+180E、U+2060……）不修剪，是拒绝 |

写入（树上的写还没有实现）：Redis 8.12 全部可写；Stack 7.2 名字里有 `'` 或 `\` 时 `SET XX` 回 nil、`DEL` 回 0；
valkey-json、Dragonfly 认不了的名字同读。**首尾空白的修剪对写同样成立，而且回 OK**：Redis 8.12、Stack 7.2、Dragonfly 上
`JSON.SET key $[' ab'] v XX` 改掉的是 `ab`（Dragonfly 对结尾的空白也一样），valkey-json 写对。

其他写法都不能当公共写法：

- **双引号**：valkey-json 按 JSON 转义解释双引号串，原样放控制字符会**静默**落空（回 `[]`，像是「路径不存在」）；
  RedisJSON 反过来，不认 `\t`、`\uXXXX`。
- **点号**（`$.a`）：RedisJSON 连中文名都认不了。

结论：单引号写法下，服务端认不了的名字以错误（或 valkey-json `JSON.TYPE` 的 nil）拒绝，看得出来；
**唯一的静默读错是首尾空白被修剪**，它不报错，回的是另一个字段的值，所以后端不拿这种名字拼路径，见「路径」。
修剪的字符全在 `char::is_whitespace` 里；零宽与格式字符四家都不修剪。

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
  拼接只有 `json::json_path` 一份，就是上面的单引号写法；名字按原始字节发，不要求是 UTF-8（valkey-json 接受非 UTF-8 的字段名）。
  数组切片 `P[a:b]` 由 `slice_path` 拼。
- **面包屑与「复制路径」的文本也由后端给**（`redis_json_display_path`，纯函数，不连服务端）：名字是 ASCII 标识符写 `.name`，
  否则写 `['…']`（转义同上），下标 `[n]`，根 `$`。它只给人看、给人复制，不拿它发命令；非 UTF-8 的字节显示成 U+FFFD。
- **首尾是空白的名字不拿来拼路径**（`json::trimmed_by_parsers`，判据 `char::is_whitespace`）。拼出的路径在 RedisJSON 与 Dragonfly 上
  会被修剪成另一个名字，读到（写到）别的字段，而且不报错——服务端的回复在这里不能当证据，这是唯一一条不等回复的判断。
  窗口里这一格直接是 `unaddressable`；以它为（或经过它的）目标的请求报 `redis.json_path_unaddressable`，什么都不发。
  判据以实测为准：「路径方言」里测到的修剪字符全在 `char::is_whitespace` 里，它只多出 U+0085、U+2028、U+2029
  （Dragonfly 拒绝、别家读对），多挡三个字符，换一条不用逐字维护的规则。零宽与格式字符不在判据里，四家都不修剪。
  代价是 Redis 8 上本来读得到的「以制表符结尾」这类名字也走「无法按路径访问」。
- 别的名字**由服务端的回复判断**，不预测：路径被以错误拒绝（valkey-json 是 `JSON.TYPE` 回 nil、其余报错），这个节点就是「无法按路径访问」。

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
| `JSON.TYPE` 说有，对应的长度命令却没有匹配、被拒（Stack 7.2 对带 `'` 的名字） | 待定，同 nil |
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

## 错误

code 在 `error_codes.rs`，`ipc.ts` 的 `ErrorArgsByCode` 镜像：

| code | args | 何时 |
|---|---|---|
| `redis.json_key_changed` | — | 任何一批的 `TYPE key` 说 key 已不存在或已不是 JSON。前端据此发 `vanished` |
| `redis.json_path_missing` | — | 以单个路径为目标的请求，目标或窗口的父路径已不存在 |
| `redis.json_node_changed` | — | 路径还在，但节点已不是要求的种类：展开的对象变成了数组、完整值的目标不再是字符串 |
| `redis.json_path_unaddressable` | — | 以单个路径为目标的请求，路径被服务端拒绝（复核过 key 还是 JSON），或路径上有首尾是空白的名字 |
| `redis.json_keys_too_large` | `limitMib` | 字段名单过 IPC 的载荷超过 `OBJECT_KEYS_PAYLOAD_LIMIT` |

窗口里的单格不报这些错，用 `JsonEntry` 的 `missing` / `stale` / `unaddressable` 表达。

## 不做

- **前端拼 JSONPath。** 一份规则写在两处，迟早不一致；路径方言的坑全在拼接上。
- **读路径用 `MULTI` 或脚本。** 只读 ACL 用户这两样都没有。
- **按位置配对 `OBJKEYS` 与通配结果**，见「定位符是名字，不是位置」。
- **用 `JSON.parse` 往返处理值**：精度、键序、重复键都会被改。后端也不把数字转成数值。
- **依赖服务端格式化（`JSON.GET … INDENT`）排版。** 子树的结果外面包着一层数组，要剥掉再整体减一级缩进；
  改用旧式路径又是另一套方言。
- **按 Dragonfly 的字符集预测哪些名字认不了。** 那是第二份实现，而且它的规则只测出了个大概（中文可以，emoji 不行）；
  服务端以错误拒绝的，由回复判断。首尾空白是例外：那里服务端不拒绝，而是读错，回复不能当证据。
- **用别的引号或转义去「救」首尾空白的名字。** 引号与转义在各家是不同的方言（见「路径方言」：双引号串 valkey-json 按 JSON 转义解释、
  RedisJSON 不认 `\uXXXX`），按实现选写法就是第二份拼接规则。这类节点走「无法按路径访问」。
- **多路径 `JSON.GET`。** 回复是以路径为键的对象，各家的键序不一样，还多一层解析；分开发 pipeline 就够了。
- **为不支持切片的服务端准备逐下标的退路。** 四家都支持 `P[a:b]`；不支持的服务端会以错误拒绝切片，
  报 `redis.command_failed`（`detail` 是服务端原文），不会静默读空。没有服务端能验证的退路不写。

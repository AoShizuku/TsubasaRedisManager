# JSON 查看器

> 提案。实现后按「落地去向」并入现在时文档，删除本文。

## 为什么单独一份

JSON 是 Redis 8 新类型里的第一个（见 [roadmap](../roadmap.md)）。它不能做成「把 STRING 编辑器指向 `JSON.GET`」：

- 它有自己的分页语义：定位符是**路径**，对象按字段名、数组按下标，和现有五种都不一样
  （[backend/ipc-contract](../backend/ipc-contract.md)「参数形状按分页语义」）。
- 四种服务端的路径方言、根路径写入对 TTL 的影响、失败时的回复形状都不一样，下面每一条都是实测结果，不是读文档读出来的。

后面几种新类型（Time Series、Vector Set……）要共用的「类型识别」也在这里定下来。

## 现状

| 位置 | 现在的表现 |
|---|---|
| `connection.rs`（`annotate_keys`、`get_key_meta`） | `TYPE` 回 `ReJSON-RL`，原样透传；前端 `keyTypes.ts` 不认识，于是显示灰点，查看器位置显示「未知类型」 |
| `connection.rs`（`size_command`） | 没有分支，元信息头没有大小 |
| `get_key_meta` 的 `OBJECT ENCODING` | 模块类型一律回 `raw`，元信息头显示「编码 raw」，没有意义 |
| `tokens.css`、`layout.css`、`controls.css` | `--t-json`、`.tdot.json`、`.chip.json` 已预留，只等类型 id 叫 `json` |
| 克隆、导出导入 | 走 `DUMP` / `RESTORE`，已经可用。跨实现（Redis ↔ Valkey ↔ Dragonfly）、跨版本（8.12 → 7.2）被拒，回 `DUMP payload version or checksum are wrong`，由现有的 `redis.key_incompatible` 接住 |
| `readonly.rs`（`READ_COMMANDS`） | 是允许列表，JSON 读命令都不在里面：只读会话的 CLI 连 `JSON.GET` 都会被拦 |
| `redisValue.ts`（`prettyJson`） | 走 `JSON.parse` → `JSON.stringify`：大于 2^53 的整数被改值，`1.0` 变成 `1`，重复键被合并，整数形式的键被提到最前。**不能复用**，见「值的文本保真」 |

## 实测

服务端：Redis 8.12.0（`redis:8-alpine`，自带全部模块，就是 e2e 的 `tsubasa-redis8`）；Redis Stack 7.2.10
（`redis/redis-stack-server:7.2.0-v18`，RedisJSON 2.6.15）；Valkey 9.2.2 + valkey-json（`valkey/valkey-bundle`）；
Dragonfly 2.0.2（e2e 的 `tsubasa-dragonfly`）。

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
| 超出 i64 / u64 范围的整数 | 存成浮点（`-9.223372036854776e18`） | 同左 | 原样，`TYPE` 是 number | 原样，但 **`TYPE` 报 string** |
| 嵌套深度 | 128 层报错 | 同左 | 128 层可以，1000 层报 `LIMIT` | 64 层可以，100 层就报 `failed to parse JSON` |
| 非 UTF-8 的字符串值 | 拒绝 | 拒绝 | **接受** | 拒绝 |
| Lua 脚本里调 JSON 命令 | 可以 | 可以 | 可以 | 可以 |
| `JSON.GET … INDENT/NEWLINE/SPACE`（服务端格式化）；旧式根路径 `.` 直接返回文档本身 | 支持 | 支持 | 支持 | 支持 |
| 跨实现 `DUMP` / `RESTORE` | 拒绝 | 拒绝 | 拒绝 | 拒绝 |

服务端格式化出来的文本就是它自己存的值：大整数、`1.0`、`-0.0` 都原样保留（Dragonfly 会把 `-0.0` 写成 `0.0`），
不经过任何 JavaScript 数值。

### 路径方言

字段名按「括号 + 单引号，只转义 `\` 和 `'`，其余字符原样放」拼路径（`$['a.b']`）。测试覆盖空格、制表符、换行、
双引号、单引号、反斜杠、方括号、`, : $ * @ / ( ) ?`、空串、纯数字、中文、emoji、NUL、DEL，
每个名字都试一遍 `GET` / `TYPE` / `SET XX` / `DEL`：

| 服务端 | 结果 |
|---|---|
| Redis 8.12 | 全部可读可写 |
| Stack 7.2 | 全部可读；名字里有 `'` 或 `\` 时，`SET XX` 回 nil、`DEL` 回 0，**写不进去**（双引号写法遇到 `\` 也一样） |
| valkey-json | 除含 NUL 的名字外都可读可写；含 NUL 时 `GET` 报错、`TYPE` 回 nil |
| Dragonfly | 只认字母数字、`.`、`-`、中文这一类；空格、引号、反斜杠、括号、上面那些符号、空串、emoji、控制字符一律 `ERR syntax error` |

其他写法都不能当公共写法：

- **双引号**：valkey-json 按 JSON 转义解释双引号串，原样放控制字符会**静默**落空（回 `[]`，像是「路径不存在」）；
  RedisJSON 反过来，不认 `\t`、`\uXXXX`。
- **点号**（`$.a`）：RedisJSON 连中文名都认不了。

单引号写法在四家上都不会**静默读错**；写入失败时，形态是 ERR、nil 或删除数为 0，都能察觉。
只要后端把 nil 和 0 当成「没有写入」报出去，Stack 7.2 的那个缺陷也不会变成静默丢写。

### 开销

Redis 8.12，按 `SLOWLOG` 记的服务端执行时间：

| 操作 | 服务端耗时 |
|---|---|
| 20 万个键的对象：`OBJLEN` / `OBJKEYS` / `TYPE $.*` / 整份 `GET` | 62µs / 17.9ms / 22.5ms / 4.9ms |
| 100 万元素的数组（内存 48 MB）：`MEMORY USAGE` / `JSON.DEBUG MEMORY` | 7.9ms / 8.0ms（都会遍历整棵树，`SAMPLES` 没用） |
| 同上：整份 `GET` | 76.8ms |
| 同上：`TYPE $[0:200]` / 尾部 200 项 `GET` / 改中间一个字段 | 90µs / 40µs / 62µs |
| 同上：`DUMP` | 370ms |

数组按下标切片的开销只和切片长度有关，和位置无关。对象没有任何按范围取字段的办法：
`OBJKEYS` 和通配符的开销都随对象宽度线性增长。

### 其他

- **FPHA**（8.x 的 `JSON.SET … FPHA FP32`，同质浮点数组的压缩存储）：读出来是展宽后的值（`0.10000000149011612`）。
  按路径写其中任何一个元素，整个数组都会悄悄退出压缩存储（实测 4136 → 16024 字节），整份写回也一样。
  没有任何命令能看出一个数组是不是 FPHA 存储。
- **ACL**：只有 `+@read` 的用户能执行 JSON 的读命令、`MEMORY USAGE` 和 `JSON.DEBUG MEMORY`，
  但**不能 `MULTI`，也不能 `EVAL`**。
- `JSON.STRLEN` 数的是 UTF-8 字节（`"中文ab"` 是 8）。

## 类型识别

这一节是所有新类型的公共部分。

- **后端一处归一。** 新增一个映射函数，把 `TYPE` 回复映射成稳定 id（`ReJSON-RL` → `json`）。`annotate_keys`、
  `get_key_meta`、克隆快照返回的 `keyType`、任务事件里的 `keyType` 都经过它，前端不认识 `ReJSON-RL` 这种串。
- **只登记有查看器的类型。** 没登记的模块类型照旧原样透传，前端照旧显示「未知」。每种类型随它的查看器一起登记，
  和能力注册表「随第一个用户登记」是同一个理由。
- 前端 `KEY_TYPES` 加 `json`；`ipc.ts` 同步；两份词典的 `viewer.type.size` 加 `json`。
- **元信息头。** `size_command` 管不了 JSON：大小取决于根是什么类型。`get_key_meta` 的第二批对 `json` 改发
  `JSON.TYPE`、`JSON.OBJLEN`、`JSON.ARRLEN`、`JSON.STRLEN`，路径都用 `$`（类型不符时回 `[null]`，不报错），
  按根的类型取一个：对象是「N 个字段」，数组是「N 项」，字符串是字节数，其他标量不显示大小。
  模块类型不发 `OBJECT ENCODING`。
- `MEMORY USAGE` 照发。对 JSON 它会遍历整棵树，100 万元素约 8ms，只在打开时发一次，可以接受。

## 两种视图

| 视图 | 适用 | 读 | 写 |
|---|---|---|---|
| **文本** | 小文档 | 整份 `JSON.GET`，由服务端格式化 | 整份写回根路径 |
| **树** | 任意大小 | 按节点懒加载，按窗口分页 | 按路径写单个节点 |

- 默认视图按 `KeyMeta.memory` 选：不超过门槛用文本，否则用树。`memory` 拿不到时（`MEMORY` 被挡或改名）用树：
  宁可多点一下，也不要在一份大文档上整份 `GET`。
- 文本视图的门槛是 `memory`，内存大小只是近似。后端拿到文本后如果超过上限，就不发给前端，回一个专门的 code，
  前端切到树并写明原因。**JSON 文本不做截断**：截断后的 JSON 不是合法 JSON，没有「显示前 N」的意义。
- 树上的任意节点都可以「以文本编辑」（同样有大小上限）。文本视图其实就是对根节点做这件事。

## 路径

- **路径只在后端拼。** IPC 传的是段数组：`{ name: <base64 字节> }` 或 `{ index: n }`。拼接规则只有一份，在 Rust 里，
  就是上面那种单引号写法，有单元测试。前端从不拼 JSONPath。名字用字节传，和 key 名同一个理由：
  valkey-json 接受非 UTF-8 的字符串。
- **用户手输的 JSONPath 原样发**，只用于查询（见「查询」）。这和 `escapeGlob`「程序拼的转义，用户输的原样」
  是同一条规则。
- 面包屑与「复制路径」也由后端给出路径文本：名字是 ASCII 标识符就写成 `.name`，否则写成 `['…']`。
- 拼出来的路径被服务端以语法错误拒绝（Dragonfly 认不了的名字、valkey-json 含 NUL 的名字）时，这个节点标成
  「无法按路径访问」：只显示名字，不提供读写入口，并写明原因。

## 读

### 定位符是名字，不是位置

展开对象时：先 `JSON.OBJKEYS` 拿到全部字段名，前端保存这份名单，虚拟化渲染。滚到哪里，就按名字取那一窗的明细。

**不把 `OBJKEYS` 和 `JSON.TYPE P.*` 这类通配结果按位置配对。** 两条命令之间如果有并发增删，结果会错位，
而且看不出来——字段 A 会显示成字段 B 的类型和值。要配得准就得放进 `MULTI`，而只读 ACL 用户不能 `MULTI`。
读路径也**不用脚本**，理由相同。

### 一窗明细

| 节点 | 第一批 | 第二批 |
|---|---|---|
| 对象 | 窗口里每个字段：`TYPE`、`OBJLEN`、`ARRLEN`、`STRLEN`（路径都用 `$` 形式，类型不符回 `[null]`） | 标量字段，以及不超过上限的字符串：按路径 `GET` |
| 数组 | 切片：`TYPE P[a:b]`、`OBJLEN P[a:b]`、`ARRLEN P[a:b]`、`STRLEN P[a:b]` | 同上，按下标 `GET` |

- 两批都是 pipeline，第一格是 `TYPE key`。key 不在了或者不再是 JSON，返回专门的 code，查看器发出 `vanished`，
  由 `KeyTab` 重取元信息（沿用 Stream 的做法）。这样就**不用去解析三种「类型不对」的错误文本**。
- 两批之间文档可能被改掉。第二批取回的值类型和第一批对不上时，这一行标成过期并给出刷新，不把错配的值显示出来。
- 对象一次列出的字段数有上限。`OBJLEN`（62µs）先判断，超过上限时不列，写明字段总数，
  提供「仍然列出」和「按名称打开字段」。

### 值的文本保真

- 后端把 `JSON.GET` 回来的 `[…]` 用 `serde_json` 的 `RawValue` 切开（开 `raw_value` feature，不是新依赖），
  **不经过任何数值转换**；数字以字面量文本过 IPC，前端原样显示。
- 标量的种类以 `GET` 回来的字面量为准，`JSON.TYPE` 只用来分容器和标量：Dragonfly 会把越界整数报成 string，
  Valkey 会把 u64 最大值报成 number 而不是 integer。所以界面不区分 integer 和 number。
- 字符串由后端解码成 `RedisText`；解不出来（valkey-json 里的非 UTF-8 字符串）就按原始字节给出，只读。
- **前端不对值做 `JSON.parse`**，文本视图的「格式化」用 Monaco 自带的格式化器（它按文本处理，不转换数值），
  不用 `prettyJson`。

### 大字符串

JSON 字符串没有范围读取。第一批已经拿到 `STRLEN`（字节数），超过 `MEMBER_VALUE_LIMIT` 的字符串第二批不取，
显示成「字符串 · 20 MiB」，由「加载完整值」走 `redis_get_full_value`：`ValueRef` 加一个 `json` 变体（key + 路径段）。
截断契约照旧：`totalBytes` 非空就只读。

## 写

### 按路径，带条件

| 动作 | 命令 | nil / 0 的含义 |
|---|---|---|
| 修改节点的值 | `JSON.SET key P v XX` | 路径已不存在 |
| 新增字段 | `JSON.SET key P['name'] v NX` | 名字已被占用，或父节点已不存在 |
| 插入 / 追加数组元素 | `JSON.ARRINSERT` / `JSON.ARRAPPEND` | 父节点已不是数组 |
| 删除节点 | `JSON.DEL key P`（不允许删根；删根就是删 key，走现有入口） | 已经不在了 |

- **nil 和 0 一律报成「没有写入」，绝不当成功。** 具体原因靠回读判断（`TYPE key`、目标路径与父路径的 `JSON.TYPE`），
  不解析各家的错误文本。回读只用来措辞，不重试。判不出原因时（例如 Stack 7.2 写不进带 `'` 或 `\` 的名字），
  报笼统的「没有写入」，`detail` 带上服务端的原始回复。
- 子路径写在四家上都保留 key 的 TTL（实测），直接发，不用脚本。

### 根路径写回走脚本

根路径整体替换在 valkey-json 和 Dragonfly 上会清掉 TTL，Dragonfly 还会把 STRING 直接覆盖掉。
所以根路径写回一律走一段脚本（这几步在四家上都验证过）：

1. `TYPE` 必须是 `ReJSON-RL`，否则拒绝；
2. 先读 `PTTL`，再 `JSON.SET key $ v`，原来有 TTL 就用 `PEXPIRE` 写回去。

**不按实现区分路径**，不去登记「哪家的根路径写入保留 TTL」这种行为差异：脚本在每家上都对，判断只会多一份要维护的东西。
`scripting` 不可用时拒绝根路径写回并说明原因，同 `redis.string_keep_ttl_unavailable` 的口径；
树上的按路径写不受影响。整份写回和 STRING 保存一样没有并发保护（backlog「STRING 保存缺并发保护」）。

### 写入的文本

后端在发送前校验：必须正好是一个 JSON 值，而且**不能有重复键**，因为各家保留的是不同的那一个。
通过后**原样发送用户的文本**，不重新序列化，数字精度因此不受影响。字符串编辑由后端把内容编码成 JSON 字符串字面量。

FPHA 数组被按路径写过之后会退出压缩存储，而且无从察觉，见「不做」。

## 查询

输入框里是用户手输的 JSONPath，原样发 `JSON.GET key <path>`，结果是匹配值组成的数组。
RedisJSON 不返回每个匹配项的路径，所以结果没法对回树上的节点：**查询结果只读**，在只读 Monaco 里显示，
超过上限就截断并写明（这是一份展示用的文本，不会写回）。

## 只读、能力、集群

- 只读会话下，所有写入口置灰，写命令照旧在 `writable_runtime` 判断。
- `READ_COMMANDS` 加上 JSON 的读命令：`JSON.GET`、`JSON.MGET`、`JSON.TYPE`、`JSON.OBJKEYS`、`JSON.OBJLEN`、`JSON.ARRLEN`、
  `JSON.STRLEN`、`JSON.ARRINDEX`、`JSON.RESP`、`JSON.DEBUG`（`COMMAND INFO` 都标着 readonly）。
- **查看器本身不登记能力**：key 能存在就说明模块已加载，命令被改名时会大声报错。根路径写回是 `scripting` 的一个新用户，
  要登进守卫表。第一个真正需要 `json` 能力项（命令级判据 `JSON.SET`，未知时允许）的是新建 JSON key，随它一起登记。
- 集群：全部是单 key 命令，`PipelineTarget::Key`，路由和现有查看器一样。读路径不用 `MULTI`，所以 executor 不需要事务变体。

## 界面

- 树要虚拟化，行高同 Key 树：CSS 变量和 JS 常量各有一份，两处一起改。登进 `architecture.md`「性能敏感区」。
- 每行：字段名或下标（等宽）、值预览（等宽）、元信息（对象「N 个字段」、数组「N 项」、字符串字节数，用 `tabular-nums`）。
- **节点类型（object / array / string……）不用类型色**：类型色只出现在三处（`visual-language.md`「类型色只出现在三处」），
  这里用弱化的文字标注。
- 当前节点的路径以面包屑显示在树的上方（等宽），可以复制。
- 节点数据放进 `shallowRef`。

## 错误码

都新增，两份词典的 `errors` 一起改：

| code | 何时 |
|---|---|
| `redis.json_key_changed` | key 已不存在，或已不是 JSON |
| `redis.json_path_missing` | 目标路径或父路径已不存在 |
| `redis.json_path_exists` | 新增时名字已被占用 |
| `redis.json_path_unaddressable` | 服务端不认由真实字段名拼出的路径 |
| `redis.json_not_written` | 服务端回 nil / 0，但回读也判不出原因 |
| `redis.json_invalid` | 用户输入的不是单个 JSON 值，或有重复键 |
| `redis.json_text_too_large` | 文本视图或「以文本编辑」超过上限 |
| `redis.json_root_write_unavailable` | `scripting` 不可用，不能写回根路径；`cause` 是能力错误 |

## 分步

每一步单独通过验证、单独提交，都在 `feat/json-viewer` 上：

1. 类型识别与元信息头；`READ_COMMANDS`。
2. 只读的树：读命令、`JsonViewer` 的树、`ValueRef` 的 `json` 变体、`tests/redis_json.rs`。
3. 文本视图：服务端格式化读取、根路径写回脚本、Monaco。
4. 树上的写：修改、新增、删除、数组插入，回读判定，错误码。
5. JSONPath 查询（只读）。

放在后面，不在这个分支：字段改名（没有原生命令，要靠脚本：取旧值 → `NX` 写新名 → 删旧名；改名后字段会移到对象末尾，
Dragonfly 上则留在字典序的位置）、新建 JSON key（`KeyWriteDialog` 加 `json` 分支，`CREATE_SCRIPT` 的那一条初始内容命令是 `JSON.SET key $ …`，
同时登记 `json` 能力项）。

## 验证

- **e2e 矩阵**：`e2e.ps1` 加上 Stack 7.2 与 valkey-bundle，再加上已有的 Redis 8 和 Dragonfly，正好覆盖上面的四列。
  上面的每张表都要变成 `tests/redis_json.rs` 里的断言：
  - 字段名字符矩阵在每一家上不会静默读错；
  - 根路径写回之后，每一家的 TTL 都还在；
  - 子路径写保留 TTL；
  - nil / 0 被判成正确的 code；
  - 大整数、`1.0` 从读到写原样往返；
  - Dragonfly 上 STRING 不会被根路径写回覆盖；
  - 只读 ACL 用户能读完整棵树。
- **单元测试**：路径拼接（含上面全部字符）、重复键校验、`RawValue` 切分、回读判定（纯函数）。
- **集群**：e2e 的集群是 `redis:7-alpine`，不带模块。JSON 在集群上的 e2e 要等 backlog 里的 Redis 8 集群；
  路由本身是现有的单 key 路径。
- **手动**：一个 100 万元素的数组和一个 20 万键的对象，确认滚动流畅、展开时没有可感知的卡顿。

## 落地去向

| 内容 | 并入 |
|---|---|
| 类型识别、元信息头的 JSON 分支 | `doc/backend/ipc-contract.md`；对照表登记映射函数 |
| 实测、路径方言、读写形状、根路径写回、错误码 | 新建 `doc/backend/json.md`，覆盖新的 `services/json.rs` 与 `tests/redis_json.rs` |
| 两种视图、树、查询、界面 | 新建 `doc/frontend/json-viewer.md`，覆盖 `JsonViewer.vue` 及其组合式函数 |
| `scripting` 的新用户 | `doc/backend/capabilities.md` 的守卫表 |
| JSON 树 | `doc/architecture.md`「性能敏感区」 |
| e2e 矩阵 | `doc/development.md` |
| `ValueRef` 的 `json` 变体 | `doc/backend/ipc-contract.md`「完整值重取」 |

两份新文档登记进 `doc/README.md` 的「代码路径 → 文档」对照表。backlog「Redis 8 新类型与能力」表里删掉 JSON 这一行。

## 待定

- 对象一次列出的字段数上限。20 万键的 `OBJKEYS` 服务端约 18ms，IPC 是几 MB。
- 文本视图的默认门槛（按 `memory`），以及文本视图与「以文本编辑」的上限。
- Dragonfly 上「无法按路径访问」的节点，要不要退一步提供「以文本查看父节点」。

## 不做

- **前端拼 JSONPath。** 一份规则写在两处，迟早不一致；路径方言的坑全在拼接上。
- **读路径用 `MULTI` 或脚本。** 只读 ACL 用户这两样都没有，而只读账号正是最常见的「看一眼生产数据」的人。
- **按位置配对 `OBJKEYS` 与通配结果**，见「定位符是名字，不是位置」。
- **用 `JSON.parse` 处理值**，包括复用 `prettyJson`：精度、键序、重复键都会被改。
- **按实现判断根路径写回保不保留 TTL**，见「根路径写回走脚本」。
- **用 `JSON.MERGE` 做保存。** 它的 `null` 表示删除，语义和替换不同。
- **多路径 `JSON.GET`。** 回复是以路径为键的对象，各家的键序不一样，还多一层解析；分开发 pipeline 就够了。
- **探测 FPHA 存储。** 没有命令能直接告诉你；拿 `JSON.DEBUG MEMORY` 和元素数相除去猜，会在别的数组上猜错。
- **多处匹配的写入**（JSONPath 一次改多处）：结果对不回节点，用户看不到自己改了什么。
- **跨实现克隆时按文本重建。** 同 [backend/key-write](../backend/key-write.md)「不做」：克隆只走原生快照。

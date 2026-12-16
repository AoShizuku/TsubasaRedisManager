# 服务端能力

覆盖：`src-tauri/src/services/capabilities.rs`、`src-tauri/src/services/connection.rs`（`probe_server`）、`src-tauri/src/state.rs`（`RedisSessionRuntime.capabilities`、`capability_sink`）、`src-tauri/src/error.rs`（`PermissionDenied`、`CapabilityUnsupported`、`AppError::classify`）、`src-tauri/src/services/values.rs` 与 `values/`（`set_string_value`、`get_hash_entries`、`set_hash_field`、`set_hash_field_ttl`、`rename_hash_field`、`stream_trim`、`get_stream_pending`、`stream_autoclaim`、`stream_nack`、`stream_ack_delete`、`stream_delete_ex`、`keep_ttl_refusal`）、`src-tauri/src/services/json.rs`（`set_value` 的根路径写回）、`src/lib/capabilities.ts`、`src/i18n/*/capabilities.ts`、`src/stores/sessions.ts`（`applyCapabilityChange`）、`src/api/events.ts`（`onCapabilityChange`）、`src-tauri/tests/redis_capabilities.rs`、`src-tauri/tests/redis_hash_save.rs`、`src-tauri/tests/redis_hash_field_ttl.rs`、`src-tauri/tests/redis_stream_groups.rs`

一条规矩：**能力不足要在界面上说，不要等用户点下去才报错。** 要说得出，就得先知道服务端会什么。
这里定的是：能力从哪里来、几种状态、未知时怎么办、权限算不算能力。

不按 `redis_version` 判断，因为它在兼容实现上会判反：Valkey 8 起它固定报 `7.2.4`，真实版本在
`valkey_version`；Dragonfly、KeyDB 报的是兼容声明，不是能力集。而且一半的能力是参数级的
（`SET KEEPTTL`、`EXPIRE NX`），只问「命令在不在」不够；模块能力（JSON、Time Series）看版本号
也得不出结论，只能问服务端。

## 三个维度，不要混在一起

| 维度 | 问题 | 来源 | 何时确定 |
|---|---|---|---|
| **身份** | 这是什么实现、什么版本 | `INFO server` | 建连时 |
| **能力** | 服务端会不会这条命令 / 这个参数 | `COMMAND INFO` + 静态注册表 | 建连时，运行时可降级 |
| **权限** | 当前用户能不能执行 | **不预检**，执行时的拒绝 | 每次执行 |

能力和权限是两件事。`COMMAND INFO` 通常是放行的，即使用户执行不了它查到的那条命令；反过来
`COMMAND` 被禁也不代表服务端不支持什么。所以 ACL 禁了 `EXPIRE` 的用户，`expireConditions` 照样是
supported——执行时报的是权限错误，不是「不支持」。

## 身份

`ConnectionOpened.server` 是 `ServerIdentity`：`flavor`、`version`（实现自己的版本）、
`compatVersion`（`redis_version` 原值，只用于展示与排障）。判定按字段，不按版本号猜，
判据是在真实服务端上实测的（`tests/redis_capabilities.rs`），以 `ServerIdentity::parse` 为准：

| 实现 | 判据 | `version` 取自 |
|---|---|---|
| Valkey | `server_name:valkey` 或存在 `valkey_version` | `valkey_version` |
| Dragonfly | 存在 `dragonfly_version` | `dragonfly_version`，剥掉 `df-v` 前缀 |
| KeyDB | `INFO server` 里有 `features` 行 | `redis_version`（KeyDB 的版本就写在这里） |
| Redis | 以上都不命中且有 `redis_version` | `redis_version` |
| unknown | `INFO` 被拒或没有任何版本字段 | — |

KeyDB 在 `INFO server` 里唯一的特有字段是 `features`。没有这一行的老 KeyDB 会被认成 Redis 6.x——
它本来就是 Redis 6 的分支，能力结论一致。Redis Stack 不是独立 flavor：它是 Redis 加模块，
模块能力走命令级判据。

界面展示一律写实现自己的名字和版本（「Valkey 8.1.1」），不写 `redis_version`。原因里的服务端标签是
`ServerIdentity::label`（不翻译）；兼容声明与真实版本不同时，`compat_note` 另给出 `redis_version`，
由前端措辞后附在括号里（「Valkey 8.1.10（兼容声明 redis_version 7.2.4）」）。

## 注册表

`services/capabilities.rs` 的 `REGISTRY` 是一张**静态**表，每一项声明判据与未知时的策略。
功能名是界面文案，在前端词典里按 `CapabilityId` 取（`capabilities.label`）。现有的项与它们的用户以 `REGISTRY` 为准。判据两种：

- **`Command(name)`**：`COMMAND INFO` 里存在即支持。
- **`Argument { command, since }`**：命令存在，且该实现的版本不低于 `since` 里给它登记的值。
  参数级能力几乎都是「某版本起」，按 flavor 列最低版本足够，且可审阅。
  - **`since` 里没登记的 flavor 得 unknown，不得 supported。** 没把握就不填，不要硬编一个版本号——
    实测某个版本支持，也不等于知道最低版本，填进去就会把更老的版本错判成「需要 x.y 及以上」。
  - `COMMAND INFO` 只能把结论往「不支持」推：命令被改名了，参数再新也发不出去。它拿不到时不改变结论，
    判据仍是版本号。

**每一项随它的第一个用户一起登记**，不预先登记没有用户的能力——没人用的条目没人验证，迟早写错。
`CapabilityId` 在 Rust 是 `serde(rename_all = "camelCase")` 的枚举，TS 侧是 `ipc.ts` 的
`CAPABILITY_IDS`（`as const` 对象，`erasableSyntaxOnly` 禁 enum），两边手改。

## 三态与 `usable`

每一项是 `Capability { state, usable, reason }`：

- `state`：`supported` / `unsupported` / `unknown`。
- `usable`：按该项「未知时」策略折算后的结论。**界面只认它。** unknown 算能用还是不能用每一项不同，
  策略只写在后端注册表一处；前端再判一遍就是第二份实现。
- `reason`：结论的依据，结构化的 `CapabilityReason`。**判断只在后端，前端只负责措辞**——前端自己拼
  「该服务端是 Redis x」在 Valkey 上就是错的。

`CapabilityReason` 按 `kind` 区分（Rust 与 `ipc.ts` 各一份，两边手改）：

| `kind` | 字段 | 何时 | 状态 |
|---|---|---|---|
| `commandListed` | `command` | 命令级判据，`COMMAND INFO` 里有 | supported |
| `available` | `server`、`compatVersion` | 参数级判据，版本够或该实现恒支持 | supported |
| `needsVersion` | `server`、`compatVersion`、`flavor`、`min` | 参数级判据，版本不够；`min` 是「7.0」 | unsupported |
| `commandMissing` | `command` | 命令不存在或已被改名 | unsupported |
| `versionUnreadable` | — | 读不到服务端版本 | unknown |
| `flavorUnregistered` | `server`、`compatVersion` | 该实现没在 `since` 里登记 | unknown |
| `probeDenied` | — | `COMMAND` 被 ACL 拒绝 | unknown |
| `probeUnavailable` | — | `COMMAND INFO` 因为别的原因拿不到 | unknown |
| `rejectedAtRuntime` | — | 运行时降级 | unsupported |

前端的句子由 `lib/capabilities.ts` 的 `capabilityReasonText` 出：功能名按 `CapabilityId` 取，原因按 `kind` 措辞，
unknown 的四种再按 `usable` 接上「照常尝试，服务端不支持时会报错」或「按不支持处理」——策略后缀不进数据，
它就是 `usable`。界面上不出现「能力」一词。

**未知时的策略**判据只有一条：**不支持时会不会静默做错事。** 会，就禁用或走降级路径；只会大声报错，
就可以允许。不一刀切置灰：一律禁用会把认不出的兼容实现上的基础功能整个挡死。

- `expireConditions` 未知时禁用：挡住的代价只是少一个选项。
- `setKeepTtl` 未知时允许：它是 STRING 保存的基础路径，服务端不认 `KEEPTTL` 时报语法错误，
  不会静默清掉 TTL（并且会触发运行时降级）。
- `scripting` 未知时允许：新建、克隆、List 按下标删除、JSON 根路径写回都靠脚本，被拒时 `EVAL` 会大声报错。
- `xtrimMinId` 未知时允许：不认 `MINID` 的服务端对整条 `XTRIM` 报语法错误，不会把阈值当成别的东西静默删错
  （并且会触发运行时降级）。
- `hashFieldTtl` 未知时禁用：`usable` 只决定字段 TTL 的操作给不给用（TTL 列、设置与移除、新增字段带过期时间），
  挡住的代价只是少一组操作。Hash 保存不看它的 `usable` 而看 `state`，见「Hash 保存」。
- `hashSetEx` 未知时允许：不认 `HSETEX` 的服务端报 unknown command 或语法错误，不会静默清掉字段 TTL
  （并且会触发运行时降级）。
- `xautoclaim`、`xnack` 未知时允许：命令级判据，不认这条命令的服务端对整条命令报 unknown command，
  不会认领错或释放错东西（并且会触发运行时降级）。
- `xackdel`、`streamRefPolicy`、`xtrimRefPolicy` 未知时禁用：不认的服务端同样只会大声报错，但用户选了 `acked`
  是因为预期它「只删大家都确认过的」，这个预期要靠能力守住，不能靠服务端碰巧拒绝；挡住的代价只是少一个入口、少一组选项。
  `xackdel`、`streamRefPolicy` 是命令级判据（`XACKDEL`、`XDELEX`），Redis 8.2 起有、Valkey 9.2 起也有。
  `xtrimRefPolicy` 管 `XTRIM` 的 `KEEPREF` / `DELREF` / `ACKED` 参数，是参数级判据（Redis 8.2 起），
  不能与 `streamRefPolicy` 合并：Valkey 9.2 有 `XDELEX` 却还不认 `XTRIM` 的策略参数（9.2.2 实测 `syntax error`）。
  Valkey 没登记 `since`（不知道哪个版本会加），得 unknown，按未知时禁用处理。

## 探测

- **建连时一个 pipeline，不增加往返**（`connection::probe_server`）：`INFO server` +
  `COMMAND INFO c1 … cN`，名单是注册表引用到的命令（`probed_commands`），静态、有限，
  回复体积有上界。回复里是 nil 的命令记为不存在。
- **探测失败绝不让连接失败。** `INFO` / `COMMAND` 会被 ACL 或 `rename-command` 拒掉，那不是连不上的理由；
  拿不到的部分落成 unknown，交给各项的未知时策略。`COMMAND` 被 ACL 拒绝与其他原因拿不到是两种 `reason`
  （`probeDenied` / `probeUnavailable`）。
- **`rename-command` 改名的命令查回 nil**，记为 unsupported，`reason` 是 `commandMissing`（「不存在或已被改名」）。
  按原名发不出去，这个结论对功能路径是对的。
- **会话级，不跨会话缓存。** 能力表放在 `RedisSessionRuntime.capabilities`。切 DB 等于新会话，会多探测一次；
  换来的是服务端升级、改完配置作废会话之后不会读到陈旧能力。
- **集群只探测一个主节点**（`PipelineTarget::AnyNode`），Sentinel 探测解析出的 master。滚动升级期间
  节点能力可能不一致，为此逐个探测所有 master 不值得，交给运行时降级兜底。
- 克隆的 transfer runtime 也会探测，但它的能力表随用随弃。克隆入口查的是用户的**浏览会话**
  （`clone_task::prepare`）。

## 功能入口守卫

前端按 `usable` 置灰并显示 `reason` 的句子；后端在入口用 `capabilities::require` 守同一条规则——
前端漏了一处，后端也不会把一个服务端不认的东西发出去。`require` 拒绝时报 `redis.capability_unsupported`，
`args` 是 `capability` 加上平铺的 `reason`，前端说出的就是置灰时那句话。

**「显示 `reason`」是写在看得见的地方**：置灰的控件旁边或下面一行写出它的句子，悬停提示只是补充。禁用的控件收不到悬停
（要包一层外壳才挂得上 `title`），而且悬停要用户先想到去试；看不出为什么灰，用户只会以为是坏了。对话框里的选项写在选项下面
（`StreamTrimDialog` 的「删除早于」与引用策略），工具条与操作条上的按钮写在那一条下面，一个入口一行「「入口」不可用：reason」
（`layout.css` 的 `.blocked-notes`；消费组页、`ListViewer`、`StringViewer` 共用）。只读会话下不写能力原因：那时入口本来就因为
只读置灰。现有的守卫点：

| 能力 | 后端入口 | 界面 |
|---|---|---|
| `expireConditions` | `start_batch_ttl_task`（带条件时，试算也拦） | `BatchTtlDialog` 条件区置灰，提示用 `reason` |
| `scripting` | `create_key`、`delete_list_item`、克隆的 `prepare`（源与目标） | `KeyWriteDialog` 横幅与提交按钮；`ListViewer` 删除按钮，原因写在工具条下面 |
| `scripting`（JSON 根路径写回） | `json::set_value` 的 `path` 为空时：不可用报 `redis.json_root_write_unavailable`（`cause` 是能力错误，同「STRING 保存」的拒绝口径），脚本的结果包 `guard`。见 [json](json.md)「根路径写回走脚本」 | JSON 文本视图的保存；树上的按路径写不受影响 |
| `setKeepTtl` | `set_string_value`，见下一节 | `StringViewer` 保存按钮（仅在它与 `scripting` 都不可用时置灰），原因写在工具条下面 |
| `xtrimMinId` | `stream_trim`（仅 `MinId`） | `StreamTrimDialog`「删除早于」选项置灰，提示用 `reason` |
| `xautoclaim` | `stream_autoclaim`，每一轮的结果包 `guard`。见 [ipc-contract](ipc-contract.md)「Stream 恢复」 | 组详情头的「认领闲置消息…」，原因写在详情头下面 |
| `xnack` | `stream_nack`，分块发送的结果包 `guard`（第一块的 unknown command 原样穿过错误翻译） | 待确认勾选条的「释放…」，原因写在勾选条下面 |
| `xackdel` | `stream_ack_delete`，同 `xnack`。见 [ipc-contract](ipc-contract.md)「Stream 引用策略」 | 待确认勾选条的「确认并删除…」，原因写在勾选条下面 |
| `streamRefPolicy` | `stream_delete_ex`（同 `xnack`） | 条目页「删除勾选」不可用时走 `ui.confirm` + `XDEL` |
| `xtrimRefPolicy` | `stream_trim` 带 `policy` 时，结果包 `guard` | `StreamTrimDialog` 的策略一节换成 `reason` |
| `hashFieldTtl` | `set_hash_field_ttl`；`set_hash_field` 带 `ttl` 时；`get_hash_entries` 不拦而是不取 TTL、结果包 `guard`。见 [ipc-contract](ipc-contract.md)「Hash 字段 TTL」 | `HashViewer` 的 TTL 列、单行与批量设置、新增字段的过期时间 |
| `hashSetEx` / `hashFieldTtl`（保存与改名） | `set_hash_field`（不带 `ttl`）、`rename_hash_field`，见「Hash 保存」 | 无：不可用时换路径，只有无路可走时由后端拒绝 |

前端的判断走 `lib/capabilities.ts` 的 `capabilityBlockedReason`。

## STRING 保存

保存只更新值、原样保留过期时间——裸 `SET` 会清掉 TTL。`set_string_value` 按 `setKeepTtl` 走三条路径：

| 状态 | 做法 |
|---|---|
| `supported` | `SET key value KEEPTTL` |
| `unknown` | 同上；服务端报错时运行时降级 |
| `unsupported` | `SET_KEEP_TTL_SCRIPT`：`PTTL` → `SET` → 有 TTL 则 `PEXPIRE`，原子执行 |

降级路径必须是脚本：分两条发会在 `SET` 与 `PEXPIRE` 之间留下永久 key 的窗口，同
`DELETE_LIST_ITEM_SCRIPT` 不拆成 `LSET` + `LREM` 的理由。如果 `scripting` 也不可用，明确拒绝保存并说明原因——
**绝不退回裸 `SET` 悄悄清掉 TTL。** 拒绝是 `redis.string_keep_ttl_unavailable`，`cause` 是 `scripting` 的能力错误
（它为什么不可用），前端接在句子后面。Hash 的三种拒绝同理：`redis.hash_keep_ttl_unavailable`（保存）、
`redis.hash_rename_unavailable`（改名）、`redis.hash_ttl_write_unavailable`（新增字段带过期时间）；JSON 根路径写回是
`redis.json_root_write_unavailable`（见 [json](json.md)「根路径写回走脚本」）。

## Hash 保存

Redis 7.4 / Valkey 9 起 Hash 字段可以各有 TTL，覆盖字段值的 `HSET` 会把该字段的 TTL 清掉（Dragonfly 同样）。
保存（`set_hash_field`，新增字段也走它）只更新值、原样保留该字段的过期时间，按 `hashSetEx` 与 `hashFieldTtl` 走：

| 条件 | 做法 |
|---|---|
| `hashSetEx.usable` | `HSETEX key KEEPTTL FIELDS 1 field value`，结果包 `guard` |
| 否则 `hashFieldTtl.state` 为 `unsupported` | 裸 `HSET`：服务端不可能有字段 TTL |
| 否则 `scripting.usable` | `SET_HASH_FIELD_KEEP_TTL_SCRIPT`：读到期时刻 → `HSET` → 写回，原子执行 |
| 都不满足 | 拒绝保存并说明原因，**绝不退回裸 `HSET`** |

新增字段时带了过期时间（`ttl`）是另一回事：写值并以给定的过期时间覆盖原有的，入口 `require(hashFieldTtl)`，
走 `HSETEX … EX` 或 `SET_HASH_FIELD_WITH_TTL_SCRIPT`，见 [ipc-contract](ipc-contract.md)「新增字段带过期时间」。

判 `hashFieldTtl` 的 **`state` 而不是 `usable`**：它未知时禁用，可未知的服务端上字段可能真有 TTL，
只有确定不支持时裸 `HSET` 才不会清掉什么。路径的选择是纯函数（`hash_save_path`、`hash_rename_path`），有单元测试。
`HashViewer` 不预先置灰编辑按钮：拒不拒绝取决于 `hashFieldTtl` 的 `state`，而界面只认 `usable`，在前端再判一遍就是
第二份实现；被拒时界面显示后端给的那个错误。

**判据是 `HPERSIST` 而不是 `HEXPIRE`**：Dragonfly 有 `HEXPIRE`、`HTTL`、`HPEXPIRETIME`、`HSETEX`，却没有
`HPERSIST`、`HPEXPIRE`、`HPTTL`、`HPEXPIREAT`，按 `HEXPIRE` 判会把整套字段 TTL 操作误判为可用。代价是 Dragonfly 上
`hashFieldTtl` 是 unsupported，而它的字段其实可以有 TTL：它的保存靠 `hashSetEx`（未知时照常尝试，实测 `KEEPTTL` 生效），
改名靠脚本，这两条都不看 `hashFieldTtl`；只有 `HSETEX` 在 Dragonfly 上被降级、或脚本不可用时，才会按 unsupported
走裸 `HSET` 而清掉字段 TTL。判据用 `Argument` 而不是 `Command`，是为了 `COMMAND` 被 ACL 拒绝时还能按版本号得出结论。

**改名**（`rename_hash_field`）是一个命令：删掉旧字段、写入新字段与新值，新字段继承旧字段的**绝对**到期时刻——
改名不续命。前端分两条发 `HDEL` 与 `HSET` 会丢 TTL，第二条失败还会丢字段。`HSETEX KEEPTTL` 只能保留同一个字段
自己的 TTL，所以改名不走它：`scripting.usable` 时走 `RENAME_HASH_FIELD_SCRIPT`；否则 `hashFieldTtl` 为 unsupported
时发 `HSET` 新 + `HDEL` 旧（不原子），再否则拒绝。新旧同名就是保存。两种写法都先写新字段再删旧字段：旧字段是唯一一个
字段时，先删会连 key 一起删掉，key 的 TTL 也就没了。

两段脚本共用开头（`hash_field_expiry_prelude!`），有三处要按原样保留：

- **读到期时刻用 `redis.pcall('HPEXPIRETIME', …)`，只把「不认识这条命令」当成「没有字段 TTL」。** Redis 脚本内回
  `Unknown Redis command called from script`，Dragonfly 回 ``unknown command `…` ``，按这两段子串认，不单独认 `unknown`
  （用户名叫 unknown 的权限拒绝里也有这个词）。**其他错误原样抛出**，不能吞掉后照样 `HSET`：ACL 禁了读 TTL 却放行
  `HSET` 的用户，就会被静默清掉 TTL。权限拒绝照常映射成 `PermissionDenied`（`HPEXPIRETIME`），见「权限错误」。
- **写回用 `HPEXPIREAT` 绝对时刻**，精确到毫秒。动数据之前先在原字段上按原值重设一次确认它可用：脚本没有回滚，
  写到一半才报错会留下一个没有 TTL 的字段。
- **Dragonfly 没有 `HPEXPIREAT`**，退到 `HTTL` 读剩余秒数、`HEXPIRE` 写回。它的字段 TTL 本来就是秒级，
  改名后的到期时刻可能差一秒以内。

## 运行时降级

受能力保护的命令如果被服务端以「不认识」拒绝，说明建连时的判断错了（判据写错、集群节点不一致、
兼容实现谎报）。`capabilities::guard` 包住这些命令的结果：

1. 本次操作按失败报告（`redis.capability_unsupported`，`args` 只有 `capability`，`detail` 是服务端原话），
   句子说明是服务端不支持、本次没有执行，而不是数据问题；
2. 会话内把该项降为 unsupported（`reason` 是 `rejectedAtRuntime`），经 `state.capability_sink` 推到
   `redis://capability-change`，前端 `applyCapabilityChange` 更新会话，界面随之置灰或换路径。

**不自动重试，也不自动切换到降级路径重做一遍**——用户点的是保存，换一种方式悄悄执行不是他确认过的东西。
下一次操作才按降级后的状态走（STRING 保存因此改走脚本；Hash 保存在 `hashSetEx` 被否定后同样改走脚本）。

只认「不认识」这一类回复（`looks_unsupported`）：命令级能力只认 `unknown command`；参数级能力
（`looks_unsupported_as_argument`）另认 `syntax error` 与 `wrong number of arguments`。脚本里的业务错误、权限拒绝、`WRONGTYPE` 都不算——
误降级会把一个可用的功能在整个会话里置灰。脚本内调用了服务端没有的命令，回的是
`Unknown Redis command called from script`，同样不算 `scripting` 不支持。

批量 TTL 带条件时，一批回复里只要有一格是「不认识这个参数」，`apply_ttl_batch` 就把它当成整批失败交给
`guard`，而不是记成一串 failed——判断错了的话整批都会同样失败。

`capability_sink` 由 `lib.rs` 的 `setup` 注入；无窗口的集成测试可以注入自己的 sink 来断言事件，
不注入时降级照常发生、只是不推送（同任务的事件出口 `task::TaskEventSink` 的做法，见 [tasks](tasks.md)「事件出口」）。

## 权限错误

权限拒绝映射成 `AppError::PermissionDenied`（`redis.permission_denied`，`args.command` 是被拒的命令），
前端说「当前用户无权执行 `EXPIRE`」，原始回复放在 `detail`。和「不支持」分开说，因为两者的处理人不同：不支持是换服务端或升级，
没权限是找管理员改 ACL。

权限没有便宜可靠的预检手段（`ACL DRYRUN`、`ACL GETUSER` 本身要管理权限），所以只在执行时报。
分类集中在 `AppError::from_redis` / `from_server_error`，executor 的错误都经过它。拒绝有三种形状，
后两种错误码是 `ERR`，只能按正文认（以 `AppError::classify` 的表为准）：

- 直接调用：`NOPERM`，正文里有命令名；
- 脚本内，Redis 7 / Valkey：`ACL failure in script`，正文里是**脚本调用的**命令名，不是 `EVAL`；
- 脚本内，Redis 6：没有命令名。此时 `args` 里没有 `command`，不点名（「当前用户无权执行脚本里调用的命令」），
  不能错点成 `EVAL`。

## 新增一项能力

1. `CapabilityId` 加一个变体，`ipc.ts` 的 `CAPABILITY_IDS` 同步；
2. `REGISTRY` 加一项：判据、未知时策略（按「会不会静默做错事」定）；`Argument` 的 `since`
   只填有把握的 flavor。功能名进两份词典的 `capabilities.label`（少一项 vue-tsc 报错）；
3. 在功能入口 `require`、在受保护的命令上 `guard`，界面按 `usable` 置灰；
4. `tests/redis_capabilities.rs` 补该项在矩阵上的结论。e2e 矩阵（Redis 5 / 6 / 7 / 8 / 集群、Valkey 8 / 9、
   KeyDB、Dragonfly）由 `npm run e2e`（`scripts/dev/e2e.mjs`）起。

## 不做

- **用 `COMMAND DOCS` 判参数级能力。** 它带参数与 `since`，但 7.0 才有，兼容实现的支持程度不一，
  回复体积也大一个量级。
- **权限预检**（`ACL DRYRUN` / `ACL GETUSER`）：本身要管理权限，见「权限错误」。
- **跨会话缓存能力**，见「探测」。
- **逐个探测集群所有 master**，见「探测」。
- **被拒后自动重试或换路径重做**，见「运行时降级」。
- **预先登记没有用户的能力。** 没有用户的条目没人验证，迟早写错；能力随第一个用到它的功能一起登记，
  见「注册表」。
- **给实测过的实现补 `since`。** Dragonfly 实测支持 `EXPIRE NX` 与 `KEEPTTL`，KeyDB 6.3 实测支持 `KEEPTTL`，
  但最低版本不知道，所以它们在 `since` 里留空、得 unknown。

# 需求池

未排期。每条先说**用户会撞上什么**，再说卡在哪——判断轻重不该需要先读代码。
排进版本后移到 [roadmap](roadmap.md)，有设计的写成提案；做完从这里删除。

## Codec 与值编辑

### msgpack 与 protobuf 只能一个一个手点

*某个 Redis 里所有 `cache:*` 都是 msgpack。每打开一个 key 都要手动点一次「编码 → MessagePack」。*

两条路都不通：这两个格式没有魔数，任意字节都可能是合法 msgpack，放进自动识别会把
所有值都认成它；而「这个连接的值默认按 msgpack 解」的设置不存在——`ConnectionConfig`
里没有 codec 字段。gzip 等有魔数的不受影响。

要做的是 codec 三层配置里的第 2 层（连接级默认，见 [backend/codec](backend/codec.md)「三层配置」）。
**只作用于 value，不作用于 key**——Spring 的典型配置是 key 明文、value 二进制，对 key 解码会把
key 名解坏。打开值时直接按默认 codec 解（压缩类可以在后端取值时就解好，省一次往返），
单 key 的手点覆盖照旧走 `CodecPicker`。**解不开必须回退原始字节并如实标注**，不能让取值失败——
一个配错的默认 codec 不该让整个 key 浏览器瘫掉（「硬规则」）；msgpack / protobuf 解析器
「解不开就抛」的严格性正是为这个用法准备的。连接级前缀规则可以一并考虑。

### 截断的 STRING 解不了码

*一个 400 KB 的 Java 序列化对象存在 STRING 里。打开它，编码菜单整个是灰的，提示值已截断；
横幅上没有「加载完整值」。*

STRING 按 `DEFAULT_VALUE_LIMIT` 截断，截断守卫（[frontend/codecs](frontend/codecs.md)「截断守卫」）
正确地拒绝解码，但 `StringViewer` 不提供下一步。后端已经具备：`redis_get_full_value` 的 `string` 变体走
窗口路径、上限 `FULL_VALUE_LIMIT`，只是没有前端调用方。要做的是在 `StringViewer` 的截断横幅上加
「加载完整值」，重取后以完整值重建链；重取回来仍超限时保持只读。

### 集合成员能解开看，但改不了

*hash 的 `user:1` 字段存着 gzip 的 JSON。抽屉里能解开看，但「编辑」是禁用的，提示「值不是 UTF-8」。*

抽屉里的解码和编辑对话框是两条互不相通的路：对话框读的是原始压缩字节，跟抽屉里
解出来的东西没有连接。STRING 有完整链路（解开 → 改 → 保存时沿链压回去），集合成员没有。

不会损坏数据——二进制与截断的值被编辑框挡着（[IPC 契约](backend/ipc-contract.md)「截断契约」），
所以是缺功能不是 bug。而 hash 字段恰恰是 msgpack / php-serialize 最常见的存放位置。

### 截断的 Set / ZSet 成员只能去 CLI 删

*一个 set 成员有 100 KB，删除按钮是灰的，提示成员被截断、请走 CLI。*

成员本身就是定位符，截断后拿不到完整字节，也没有别的定位符可以重取，所以界面禁用了删除。
要在界面里删，得换一种不需要完整字节的定位方式，例如按模式的批量删除任务（`SSCAN` / `ZSCAN` 在后端拿到
完整字节再删）。

### 全是控制字符的值被当成可编辑的文本

*两个位图 key，文本模式下一个显示十六进制、只读；另一个是满屏红底的 `NUL` 标记，还能编辑。*

文本模式区分「文本 / 二进制」只看字节是不是合法 UTF-8（`redis_values::build_text`、`isBinaryText`），
而 `0x00–0x7F` 每个字节单独都是合法 UTF-8。位图里一个字节 ≥ `0x80` 当且仅当它下标 0 那一位是 1，
所以从没置过 offset 为 8 的倍数的那一位的位图，整段都被当成「文本」，Monaco 把控制字符画成 `NUL` 标记。
不只位图：任何以控制字符为主的值都一样，看不懂却放开了编辑。

方向是前端加一条「像不像文本」的判断：合法 UTF-8，但除 `\t` `\n` `\r` 外的 C0 控制字符**占比**超过阈值，
就按二进制对待——显示十六进制、编辑器只读，横幅指向位图模式或编解码器。`RedisText` 契约不动：
UTF-8 只决定怎么无损传输，怎么显示由前端定。

- **按占比，不按「出现一个 NUL」**：git 那样一刀切会误伤 PHP 序列化——带 private / protected 属性的对象
  含零星 `\0`，现在能在文本模式下直接改，改成只读就是退化。阈值要拿真实样本定。
- 要定范围：只改 StringViewer，还是 `isBinaryText` / `textEditBlockedReason` 的所有调用方
  （Hash / List 编辑框、抽屉）一起改，保持各处一致。

### 序列化结构解出来只能看

*一个 msgpack 值解出来是 `{user: {id: 12345678901234567890, tags: [...]}}`，能看，编辑器是只读的。*

展示文本故意不是能读回结构的格式：做成 JSON 就等于「把结构压成文本再读回来」，
int64 精度、二进制字段、非字符串 map key 正是在那一步丢掉的。要做的是树形逐字段编辑；
三个可往返解析器的 `encode` 已经写好（现在只用于往返自检），保存路径的形状也已就位：
`RENDERER_CODECS[c].encode(node)` 拿到字节，再把链上**前缀**那几层压缩交给 `encodeAlongChain`。
pickle 与 Java 序列化永远不进这条路（安全边界），界面上靠 `Editable.kind` 说成另一句话。

两种只读要分清：「重编回去就不是原字节了」是数据的性质，做出编辑器也不能保存；
「结构完整可逆但没有编辑器」是工具的能力，这一条做完就能编。

## Stream

### 追加消息超时后不敢重试

*在界面上追加一条消息，请求超时了。ID 用的是 `*`，再点一次可能写进两条，不点又不知道写没写进去。*

现在的做法是不做「结果待确认」、由用户自己判断（[frontend/stream-viewer](frontend/stream-viewer.md)「不做」）：`*` 的新 ID
由服务端生成，超时就拿不到，没有可核对的东西。Redis 8.6 的 `XADD … IDMP <pid> <iid>` / `IDMPAUTO <pid>` 让服务端按生产者与
消息 ID 去重，重试就是安全的（[Stream 幂等](https://redis.io/docs/latest/develop/data-types/streams/idempotency/)）。
按能力开放，不可用时保持现状；`pid` 用什么（每个会话一个，还是让用户填）要先定。

### 看不到正在流入的消息

*排查消费者为什么没收到消息：想盯着一个 Stream 看新消息进来，或者以某个消费组的身份读一条试试，只能去 CLI 开 `XREAD BLOCK`。*

查看器只有按 ID 区间的分页，刷新才看得到新条目。实时读要阻塞，得走 `open_dedicated_client`（同 Monitor / 订阅，
不设响应超时）；以消费组身份读（`XREADGROUP`）会把消息记进 PEL，是写操作，只读会话不给。8.10 的 `MAXCOUNT` / `MAXSIZE`
能限制一次回复的总量，大消息流里有用，按能力开放（[XREADGROUP](https://redis.io/docs/latest/commands/xreadgroup/)）。

### 从待确认消息跳到条目

*消费组里有一条投递了十几次还没确认的消息，想看它的内容：记下 ID、切到条目页、一页页往回翻去找。*

PEL 里的 ID 可能早已不在已加载的条目页里，跳过去要按 ID 重新定位分页（从那个 ID 起读一页，而不是在已加载的行里找），
条目也可能早已被删掉、只剩一条悬空引用，这时要说清楚而不是停在一张空表上。

## JSON

### JSON 字段不能直接改名

*一份用户资料里有个字段叫 `nick_name`，想改成 `nickname`：树上没有改名，只能对父对象「以文本编辑」，在文本里找到这个键改掉再保存。*

服务端没有改名命令，要靠一段脚本：取旧值 → `JSON.SET … NX` 写新名 → `JSON.DEL` 删旧名。改名后字段会移到对象末尾
（插入序），Dragonfly 上则留在字典序的位置，和「原地改个名字」的直觉不同，界面要说清楚。新名字拼路径的限制同新增字段：
拼不得的名字、含 `/` 或 `~` 的名字都不能按路径新建（[backend/json](backend/json.md)「路径」「按路径，带条件」），
这类还是只能经父对象的文本改。

### 新建 Key 不能建 JSON

*想在测试库里放一份 JSON 配置：新建 Key 对话框里没有 JSON，只能去 CLI 敲 `JSON.SET`。*

`KeyWriteDialog` 加 `json` 分支。新建走 `CREATE_SCRIPT`（[backend/key-write](backend/key-write.md)「创建原子性」），
JSON 那一条初始内容命令是 `JSON.SET key $ …`。同时登记 `json` 能力项：命令级判据 `JSON.SET`，未知时允许（不认的服务端
会大声报错），步骤见 [backend/capabilities](backend/capabilities.md)「新增一项能力」。查看器本身不需要这一项——key 能存在，
模块就已经加载（[backend/json](backend/json.md)「不做」）；新建时服务端可能根本没装模块，入口要先说出来。

## ZSet 的 Geo 子模式

与 STRING 的位图模式（[frontend/bitmap-mode](frontend/bitmap-mode.md)）同一思路：Geo 不是独立类型，而是对 ZSet 分数的
geohash 解释，可以做成 ZSetViewer 的显式查看模式，不自动识别、不加第七种类型。

## Redis 8 新类型与能力

不做成一个「Redis 8 支持」开关，按能力逐项开放：每个功能连同自己的能力登记项一起提交，
见 [backend/capabilities](backend/capabilities.md)「新增一项能力」。8.0 整合了 JSON、Time Series、
Search、Vector Set 和五种概率结构；8.8 增加 Array
（[8.0](https://redis.io/docs/latest/develop/whats-new/8-0/)、[8.8](https://redis.io/docs/latest/develop/whats-new/8-8/)、
[8.10](https://redis.io/docs/latest/develop/whats-new/8-10/)）。

| 优先级 | 能力 | 最小可用范围 |
|---|---|---|
| 中高 | Time Series | 范围查询、降采样、标签 / 规则、折线图、追加样本 |
| 中 | Vector Set | 成员、维度 / 属性、相似搜索、添加与删除 |
| 中低 | Array | 稀疏下标浏览与 `ARSCAN`，不能复用 List 分页语义 |
| 低 | Bloom / Cuckoo / CMS / TopK / TDigest | INFO + 查询 / 写入面板；多数结构无法枚举原始成员 |

Search 不属于单 Key 查看器，应独立做成「索引与查询 Workbench」：索引列表、schema、查询、聚合、profile。

### STRING 保存缺并发保护

*两个人同时改同一个 STRING，后保存的人静默覆盖前一个人的修改。*

Redis 8.4 起可以用 `DIGEST` + `SET IFDEQ` 做条件写
（[条件写](https://redis.io/docs/latest/develop/using-commands/transactions/)），按能力开放。

JSON 同样没有：整份写回覆盖两次打开之间别处的修改；数组上按下标的插入、修改、删除写的是服务端此刻在这个下标上的那一项，
别处在前面增删过元素，就会落到界面上那一项的邻居上，命令照样成功（[backend/json](backend/json.md)「根路径写回走脚本」
「按路径，带条件」）。

## TTL

### Key 失效时未保存的编辑直接丢

*在 `session:42` 的 String 编辑器里改到一半，切出去查个东西，回来整页变成「该 Key 已不存在」，改的内容没了。*

key 标签页在窗口聚焦、倒计时归零时会自动重取元信息（[frontend/ttl](frontend/ttl.md)「倒计时在本地递减，不轮询服务端」），
发现 key 不在就把整页换成失效态，查看器连同编辑器一起卸掉。手点刷新、关标签页本来也会丢，但那是用户自己动的手；
自动重同步让它在用户没操作的时候发生。

不只 STRING：JSON 的文本视图与「以文本编辑」对话框的草稿也挂在查看器上，一样随之丢掉。而且不只失效：切换标签页、
单击别的 key 顶掉预览页，同样无确认地丢——`MainArea` 只挂活动标签页，`KeyTab` 连同查看器整个卸载；同会话的 keyspace
版本号变了（新建 Key、批量操作、导入、克隆完成）也会让查看器重挂。完整清单见
[frontend/json-viewer](frontend/json-viewer.md)「草稿在哪里会丢」。

查看器自己能拦的已经拦了（JSON 文本视图的刷新、关掉「以文本编辑」对话框前确认），但 dirty 都不对外暴露
（`StringViewer.vue`、`useJsonTextDoc` 各有一个），`KeyTab.vue` 与 `MainArea` 不知道。
要做的是标签级的草稿守卫：查看器把 dirty 报给 `KeyTab.vue`，切走、关闭、重挂前确认，标签上显示未保存标记；
dirty 时不切失效态，改成顶部横幅说明 key 已不存在、编辑内容还在。STRING 这时保存等于重新创建（不带 TTL），按钮文案要说清楚；
JSON 的整份写回在 key 不在时什么都不写（`redis.json_key_changed`），文本视图已经就地留着草稿、给「复制草稿」。

### 按模式批量改 Hash 字段的过期时间

*一个十万字段的 `sessions` Hash，想给所有 `tmp:*` 字段补上 1 小时过期，只能一页页加载、全选、设置，反复几百次。*

Hash 查看器的批量设置只作用于勾选的已加载字段（[frontend/ttl](frontend/ttl.md)「Hash 字段 TTL」），一次同步请求做完。
按模式改整个 Hash 要 `HSCAN` 全量字段再分批 `HEXPIRE`，耗时不可控，得像 key 级批量 TTL 一样做成后台任务：
进度、停止、试算、「未变更」计数（[frontend/batch](frontend/batch.md)），集群下单个 Hash 只在一个节点上，落点不成问题。

## 新建与克隆

### 克隆只能一个一个来，大 Key 克隆不了

*想把 `session:*` 整片复制到测试环境，只能逐个右键「克隆 Key…」；其中一个 80 MiB 的 key 直接被拒，
提示超过单 Key 上限。*

单 Key 克隆把整份 `DUMP` 放进内存（`DUMP` 没有范围读取），所以有 `MAX_DUMP_BYTES` 上限，
全应用也只允许一个在途传输（`TRANSFER_SLOT`），见 [backend/key-write](backend/key-write.md)「大值边界」。
批量克隆要做成任务：模式扫描、逐 key 快照与恢复（集群下的落点见 [backend/cluster](backend/cluster.md)
「批量写：按节点整批或逐 key」）、进度口径，以及同名冲突是整体停止还是跳过并计数——单 Key 的「同名即停」不能直接照搬。
更大的值没有原生的分块快照，需要另外设计迁移路径。

## Key 树与 Key 名

### 改名会静默覆盖同名 key

*把 `user:1` 改名成 `user:2`，而 `user:2` 已经存在：原来的 `user:2` 连同它的值被覆盖掉，界面上没有任何提示。*

`values::rename_key` 发的是 `RENAME`，`KeyTab.vue` 的 `commitRename` 也不先查目标是否存在。新建与克隆遇到同名一律停下
（[backend/key-write](backend/key-write.md)「不做」），改名是唯一会覆盖的入口；设计稿 `doc/fe_ref/04-settings.html`
也把「RENAME 覆盖」列在「执行前需要确认的命令」里。默认改走 `RENAMENX`，返回 0 时说明目标已存在，由用户确认后再
`RENAME` 覆盖。集群下跨槽位改名服务端回 `CROSSSLOT`，现在只显示笼统的 `redis.command_failed`，可以一并说清楚。

### 改名会去掉 key 名首尾的空格

*key 名是 `foo `（带一个尾随空格），点改名后一个字没改直接回车，key 被改成了 `foo`。*

`commitRename` 先 `trim()` 再和原名比较。空格是 key 名的一部分，新建与克隆的输入框都不 trim
（[frontend/key-write-dialog](frontend/key-write-dialog.md)「名称与字节」），改名应当同一口径：输入与原名完全相同才算没改。

### 以分隔符开头的 key 让文件夹操作落到整个 DB

*库里有 `:foo` 这样以分隔符开头的 key，树的根上就多出一个名字为空的文件夹。右键它选「批量设置 TTL…」，
对话框里的模式是 `*`，确认之后整个 DB 的 key 都会被改过期时间；「导出…」「在 Key 浏览器中打开」同样是整个 DB，
「批量删除…」「在此搜索」点了没反应。*

切段时 `:foo` 的第一段是空串，于是有一个 path 为 `''` 的文件夹。`KeyTree.vue` 的 `ctxPrefix()` 对它返回 `''`，
而 `keyTree.ts` 的 `matchPatternFor('')` 把空前缀当成「整个 DB」返回 `*`，本该是 `:*`。要把「没有前缀」与「前缀是一个空段」
分开：只有前者是整个 DB，后者的模式是转义后的分隔符加 `*`，`forgetPrefix`、前缀权威、「在此搜索」都按这个口径。
`openBatchDeleteFor` 里「今天 ctxSegment 走不到空串」的注释也不成立。

### 部分不可见字符在 key 名里原样显示

*一个 key 名里有 U+202E（从右到左覆盖）：`user:` 后面接 U+202E 再接 `gnp.exe`，在删除确认框里显示成 `user:exe.png`。
零宽字符、C1 控制字符（U+0080–U+009F）、行分隔符 U+2028 也都原样显示，界面上看不出来。*

`redisKey.ts` 的显示规则只转义 C0 与 DEL（[frontend/key-tree](frontend/key-tree.md)「显示：`keyLabel`」）。扩大转义范围时注意两点：
`hex()` 输出的是码点，码点大于 0x7F 时 `\x85` 会与非法字节 0x85 撞车，要么转义成它的 UTF-8 字节（`\xc2\x85`），
要么另用 `\u{…}` 写法；`NEEDS_ESCAPE` 要同步扩大，保住「原样显示与转义写法互不相等」，`redisKey.test.ts` 的穷举用例要跟着扩字母表。

## 诊断

- **Slow Log + `HOTKEYS`（8.6）+ 集群 `CLUSTER SLOT-STATS`**——比持续开 MONITOR 更适合日常诊断
  （[HOTKEYS](https://redis.io/docs/latest/commands/hotkeys/)、[SLOT-STATS](https://redis.io/docs/latest/commands/cluster-slot-stats/)）。

## 其他

- **订阅标签页静默丢消息**：环形上限以外的消息被丢弃，但不像 Monitor 那样显示丢了多少
  （`PubSubTab.vue` 没有渲染 `useTaskStream` 的 `dropped`）。
- **命令日志的密码脱敏不全**：`events::summarize_args` 只看 `CONFIG SET` 的第一对参数，在 CLI 里执行
  `CONFIG SET appendonly yes requirepass <密码>` 时，密码会原样写进 `redis://command-log` 事件。前端目前没有订阅这个频道
  （`onCommandLog` 没有调用方），所以还没有界面能看到；做命令日志面板之前先改成按参数对逐个判断。
- **深色主题**：设置里的开关是灰的。`tokens.css` 只有浅色一套令牌；颜色都走变量，
  加主题主要是补一套覆盖。
- **CLI 补全与语法提示**：基于运行时 `COMMAND DOCS`，覆盖 8.x 长尾命令，同时避免把第三方命令文档复制进仓库。
- **没有密钥链的 Linux 上，密码每次都要重输**：`doc/proposals/platform-assumptions.md`「凭据存储」落地后，
  这类环境只能用「仅本次使用」。可以加一个由用户主动开启的明文存储：秘密单独放进一个仅本人可读（0600）的文件，
  不写进 `connections.json`；只在后端判定密钥链不可用时提供，开启时说明它防不住同一用户的其他进程和备份。
- **Pub/Sub 发布**：现在只有订阅。
- **Key 对比 / 分割视图**：比较 JSON、Hash 和不同环境。
- **e2e 版本矩阵**：缺 Redis 8.x 集群（现有实例以 `scripts/dev/e2e.ps1` 为准）。现有的集群不带模块，
  所以 JSON 在集群上没有 e2e；它的读写都是单 key 命令（`PipelineTarget::Key`），路由与别的查看器相同。

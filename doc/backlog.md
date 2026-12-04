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

### Stream 的消费组与 PEL 只能去 CLI 管

*一个消费组卡着几百条待确认消息，持有它们的消费者早就下线了。想看是谁持有、认领给别的消费者或者直接确认掉，
只能去 CLI。删条目时界面会警告「待确认消息会悬空」，但没有办法先把它们处理掉。*

条目的追加、删除、裁剪已经有了（[frontend/stream-viewer](frontend/stream-viewer.md)），消费组页只读、只有
`XINFO GROUPS` 的四个字段。剩下的分两层：

- **v2**：查看与管理消费组——`XINFO CONSUMERS`、`XPENDING` 明细、创建 / 删除消费组、设置 group ID、删除消费者。
- **v3**：恢复与清理工作流：`XACK`、`XAUTOCLAIM`、Redis 8.2 的 `XACKDEL` / `XDELEX`、8.8 的 `XNACK`；
  以及 8.2 给 `XADD` / `XTRIM` 加的 `KEEPREF` / `DELREF` / `ACKED`，能从根上处理「删条目让 PEL 悬空」。
  必须清楚标明会改变 PEL 或删除消息。

`XADD` 高级选项按能力开放：8.2 引用清理策略；8.6 `IDMP` / `IDMPAUTO` 幂等生产；
如果以后提供实时 `XREAD` / `XREADGROUP`，8.10 的 `MAXCOUNT` / `MAXSIZE` 限制总回复。
参考：[Stream 幂等](https://redis.io/docs/latest/develop/data-types/streams/idempotency/)、
[XREADGROUP](https://redis.io/docs/latest/commands/xreadgroup/)

## Bitmap

*用 `SETBIT` 记的状态（某人本月的签到、一排功能开关）在 StringViewer 里只是一串不可见字节。
想知道哪几位是 1，要么自己转 hex 心算——字节内 offset 0 是最高位，很容易数反——要么在 CLI
一位一位敲 `GETBIT`。业务代码把位写偏一格这种 bug，不把整片位铺开根本看不出来。*

Redis 官方明确 Bitmap 不是独立类型，而是对 String 的位操作解释
（[文档](https://redis.io/docs/latest/develop/data-types/bitmaps/)）。做成 StringViewer 的「位图」模式：

- 不自动识别——任意字符串都能解释成 bitmap，没有可靠魔数。
- 分页读取小窗口（512–4096 字节）；不能把 256 KiB 窗口直接渲染成两百多万个 bit DOM。
- 0/1 网格，行首显示 byte / bit offset；悬停显示 offset、所在字节与字节内下标；支持跳转。
- 查找下一个 0/1：当前字节剩余的位本地查，查不到再从下一字节起 `BITPOS`（字节单位，
  不需要 7.0 的 `BIT` 单位）；找 0 必须显式给 end，否则全 1 的值返回越界位置。
- 窗口内计数对已读字节本地 popcount；全量 `BITCOUNT` 对大 key 可能阻塞，显式触发或走任务。
- 单击只选中；翻转走按钮或 Space，即 `SETBIT`，写完可撤销。只读会话禁用。
- 网格只画值里存在的位，误点不会扩展值。跳转框输入值之外的 offset 时，写明会补零扩展到多大，
  确认后才 `SETBIT`；补零超过 1 MiB 走危险确认（一次分配、阻塞服务端）。扩展不能撤销缩回。

提案见 [proposals/bitmap-mode](proposals/bitmap-mode.md)，原型见 [fe_ref/08-bitmap.html](fe_ref/08-bitmap.html)。

不做：

- 多 key `BITOP`——必须写目标 key，集群下要求同槽位（CROSSSLOT），大 key 阻塞主线程。
  在 GUI 里为算一次交并集往库里写结果，没人敢用。
- `BITFIELD` 位域读写——布局（`u4` / `i16`、起始 offset）不在数据里，每次都要用户声明，
  用的人少；有真实场景再另起条目。

同一思路以后可用于 ZSet 的 Geo 子模式。

## Redis 8 新类型与能力

不做成一个「Redis 8 支持」开关，按能力逐项开放：每个功能连同自己的能力登记项一起提交，
见 [backend/capabilities](backend/capabilities.md)「新增一项能力」。8.0 整合了 JSON、Time Series、
Search、Vector Set 和五种概率结构；8.8 增加 Array
（[8.0](https://redis.io/docs/latest/develop/whats-new/8-0/)、[8.8](https://redis.io/docs/latest/develop/whats-new/8-8/)、
[8.10](https://redis.io/docs/latest/develop/whats-new/8-10/)）。

| 优先级 | 能力 | 最小可用范围 |
|---|---|---|
| 高 | JSON | 懒加载树、JSONPath、路径级读写，避免整文档搬运 |
| 中高 | Time Series | 范围查询、降采样、标签 / 规则、折线图、追加样本 |
| 中 | Vector Set | 成员、维度 / 属性、相似搜索、添加与删除 |
| 中低 | Array | 稀疏下标浏览与 `ARSCAN`，不能复用 List 分页语义 |
| 低 | Bloom / Cuckoo / CMS / TopK / TDigest | INFO + 查询 / 写入面板；多数结构无法枚举原始成员 |

Search 不属于单 Key 查看器，应独立做成「索引与查询 Workbench」：索引列表、schema、查询、聚合、profile。

### STRING 保存缺并发保护

*两个人同时改同一个 STRING，后保存的人静默覆盖前一个人的修改。*

Redis 8.4 起可以用 `DIGEST` + `SET IFDEQ` 做条件写
（[条件写](https://redis.io/docs/latest/develop/using-commands/transactions/)），按能力开放。

## TTL

### Key 失效时未保存的编辑直接丢

*在 `session:42` 的 String 编辑器里改到一半，切出去查个东西，回来整页变成「该 Key 已不存在」，改的内容没了。*

key 标签页在窗口聚焦、倒计时归零时会自动重取元信息（[frontend/ttl](frontend/ttl.md)「倒计时在本地递减，不轮询服务端」），
发现 key 不在就把整页换成失效态，查看器连同编辑器一起卸掉。手点刷新、关标签页本来也会丢，但那是用户自己动的手；
自动重同步让它在用户没操作的时候发生。项目里目前没有任何 dirty 保护：`StringViewer.vue` 有 `dirty`，但不对外暴露。
要做的是查看器把 dirty 报给 `KeyTab.vue`，dirty 时不切失效态，改成顶部横幅说明 key 已不存在、编辑内容还在；
这时保存等于重新创建（不带 TTL），按钮文案要说清楚。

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

## 诊断

- **Slow Log + `HOTKEYS`（8.6）+ 集群 `CLUSTER SLOT-STATS`**——比持续开 MONITOR 更适合日常诊断
  （[HOTKEYS](https://redis.io/docs/latest/commands/hotkeys/)、[SLOT-STATS](https://redis.io/docs/latest/commands/cluster-slot-stats/)）。

## 会话与连接

### CLI 里改连接状态的命令会弄坏整个会话

*在可写连接的 CLI 里敲了 `MULTI` 忘了 `EXEC`，之后打开 key、保存值全都卡住或返回 `QUEUED`，侧栏看起来一切正常。*

CLI 与功能路径共用会话的 executor（[backend/sessions](backend/sessions.md)「CLI 不能切库」）。切库那一类
（`SELECT` / `RESET`）已经在 `execute_cli` 里拒了，但还有一批命令改的是连接级状态，同样会波及同一会话上的
标签页与任务：

| 命令 | 对共用连接的影响 |
|---|---|
| `MULTI`（以及 `WATCH`） | 之后功能路径的命令被排进事务队列而不执行，直到有人发 `EXEC` / `DISCARD` |
| `SUBSCRIBE` / `PSUBSCRIBE` / `MONITOR` | 连接进入推送模式，正常的请求 / 应答全部失效 |
| `CLIENT REPLY OFF` / `SKIP` | 服务端不再回复，下一条功能路径命令挂到响应超时 |
| `HELLO 3` | 连接切到 RESP3，功能路径按 RESP2 写的解析可能读错回包 |
| `AUTH` / `HELLO … AUTH` | 整个会话换成另一个 ACL 用户，功能路径的权限跟着变 |
| `CLIENT SETNAME` / `TRACKING` / `NO-EVICT`，集群上的 `READONLY` / `READWRITE` | 改的是整个会话的连接属性，影响较轻 |

要做的是按影响分档：前四行与切库同理在 `execute_cli` 里拒绝（订阅与 Monitor 有专门的标签页，走
`open_dedicated_client`）；`AUTH` 要想清楚是拒绝还是引导去改连接配置；最后一行可以放行。
表里的影响由读代码与协议推断，**未实测**（redis-rs 的多路复用连接对其中几条可能另有反应），
做之前先逐条用 e2e 确认。

### 非 UTF-8 的 key 名扫不出来

*库里只要有一个二进制 key 名，侧栏那一页就报错，同一页里的其他 key 也看不到。*

IPC 上 key 名是 `String`，`connection::parse_scan_response` 遇到非 UTF-8 的 key 直接让整页失败。
要做的是 key 名也改成字节表示（同 `RedisText` 的思路），牵涉所有以 key 为参数的命令。

## 其他

- **订阅标签页静默丢消息**：环形上限以外的消息被丢弃，但不像 Monitor 那样显示丢了多少
  （`PubSubTab.vue` 没有渲染 `useTaskStream` 的 `dropped`）。
- **深色主题**：设置里的开关是灰的。`tokens.css` 只有浅色一套令牌；颜色都走变量，
  加主题主要是补一套覆盖。
- **CLI 补全与语法提示**：基于运行时 `COMMAND DOCS`，覆盖 8.x 长尾命令，同时避免把第三方命令文档复制进仓库。
- **Pub/Sub 发布**：现在只有订阅。
- **Key 对比 / 分割视图**：比较 JSON、Hash 和不同环境。
- **e2e 版本矩阵**：缺 Redis 8.x 单机 / 集群（现有实例以 `scripts/dev/e2e.ps1` 为准）；
  做 JSON、Time Series 时再加 Redis Stack 7.x。

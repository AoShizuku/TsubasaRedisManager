# Tsubasa Redis Manager

Vue 3 + Tauri v2 桌面 Redis 客户端。ARDM 的演进版本，但**代码完全独立重写**。

文档在 `doc/`，从 [doc/README.md](doc/README.md) 进入。本文件只放每个任务都要知道的硬规则，
理由与细节在链接的文档里。

## 硬约束：来源与许可

这是这个仓库存在的前提，比任何技术选择都优先。

- **不要把第三方源码复制进仓库。** `PROVENANCE.md` 规定任何复制进来的第三方源码
  都必须在 `THIRD_PARTY_NOTICES.md` 里登记版权与许可声明。因此 shadcn-vue
  **刻意没有采用**（它的分发方式就是复制组件源码进你的仓库），改用它底层的
  `reka-ui` 作为普通 npm 依赖 —— 行为用 reka-ui，外观用本仓库自己的 CSS。
- **不要参考或移植 ARDM 的前端代码。** 功能行为、Redis 协议行为、Tauri 命令契约
  可以作为兼容性要求；组件结构、样式、文案、资源、测试必须独立编写。
- 新增运行时依赖后跑 `node scripts/dev/gen-notices.mjs`，重新生成
  `THIRD_PARTY_NOTICES.md`（清单）与 `THIRD_PARTY_LICENSES.txt`（许可证全文）。
  **这两个文件是生成的，不要手改** —— 只有 `MANUAL_NOTES` 那一节是手写的。
- 本仓库以 MIT 发布（`LICENSE`）。monaco 打包的 Codicon 字体是 CC BY 4.0，
  归属显示在设置→关于里 —— 这类许可要求署名传达给**运行程序的人**，只写进
  仓库文件不算。同页的「查看全文」打开随程序分发的 `THIRD_PARTY_LICENSES.txt`
  （`bundle.resources` 声明，`native_open_licenses` 解析路径）。

## 常用命令

```sh
npm run dev          # vite dev server（127.0.0.1:1420）
npm run tauri:dev    # 完整桌面应用
npm run check        # 文案检查 + build + clippy + cargo test（不需要 Redis）
npm test             # 前端 vitest
npm run test:webkit  # codec 用例在 Playwright WebKit（JSC）里再跑一遍；首次先 npx playwright install webkit
npm run e2e          # 起本地 Redis（单机 + 集群）跑 e2e；npm run e2e -- --down 拆掉
```

命令在 Windows 与 Linux 上相同；Linux 先装系统包与 rustup，见「环境」。

- **e2e 测试默认 `#[ignore]`，不要去掉** —— `npm run check` 必须在没有 Redis 的机器上也能跑。
  改动 `services/values.rs`（含 `values/`）或连接层之后跑一次 e2e。见 [development](doc/development.md)。
- `vue-tsc` 开着 `noUnusedLocals` / `noUnusedParameters` / `erasableSyntaxOnly`，
  所以**不能用 enum、不能用参数属性**，改用 `as const` 对象 + 联合类型。

## 文档

- **文档描述系统现在的样子，与代码同一个提交修改。** 改到某段代码时，按
  [doc/README.md](doc/README.md) 的「代码路径 → 文档」对照表核对对应文档。
- 实现过程、返工、踩坑**不进文档**：写进提交信息，或写在出事的那行代码旁。
- 未实现的设计写 `doc/proposals/`，未排期的需求写 `doc/backlog.md`。
- 引用文档写「路径 + 标题原文」，如 `doc/backend/tasks.md「进度口径」`；标题不编号。

## 分支、提交与发布

- `main` 只承载已发布状态，每次发版从 `develop` 快进；`develop` 是集成分支，须随时可发布。
  外部 PR 以 `develop` 为目标。**不从 main 拉 hotfix**（分叉后 main 无法再快进）；
  develop 已有未发布功能时，紧急修复随下一版发布。
- 新功能从 `develop` 开 `feat/<主题>`，代码与文档在同一分支；多个目标逐个完成，通过验证后各自提交，
  不攒成一个大提交。bugfix 与纯文档（含 `doc/proposals/` 的提案）可直接提交到 `develop`。
- 关卡按去向分级：直接提交 develop 前跑 `npm run check` 与 `npm test`，改到 `services/values.rs`
  （含 `values/`）或连接层再跑相关 e2e；**功能分支合入 develop、发版快进 main 前**，对最终代码跑 `npm run check`、
  `npm test` 与全量 `npm run e2e`，必须全绿。rebase 或解决冲突后重跑。
- **CI 的 macOS 按需手动触发**，推送与 PR 只跑 Windows 与 Linux（macOS runner 高峰期常分不到机器）。
  两个时点要跑 `gh workflow run ci.yml --ref <分支>` 并等三个平台全绿：改到 macOS 专属代码（`cfg(target_os = "macos")`、
  `tauri.macos.conf.json`、`isMac` 分支、Apple 钥匙串）的分支合入 develop 前；发版快进 main 前对 develop。
  macOS 那条约 15 分钟没分到机器会被自动取消，不是代码的问题，用 `gh run rerun <run id> --failed` 重跑。
  见 [development](doc/development.md)「CI 与发布」。
- **合入 develop、快进 main 由用户授权**，已有明确授权无须重复确认。合并前 fetch origin；
  目标分支是源分支祖先时快进，有分叉先 rebase 并重新验证，保持线性历史。合并并推送后删除本地与远程功能分支。
- **是否发布由用户定**。版本号按 `Unreleased` 内容定：有新功能升 minor，只有修复升 patch；三处版本号一起改。
  tag 只打在 main 上，等于 `v<版本>`。步骤见 [development](doc/development.md)「CI 与发布」。
- 提交信息中文，Conventional Commits 风格（`feat:` / `fix(...)` / `docs(...)` / `test(...)` / `chore:`）；
  用户可见的变化记入 `CHANGELOG.md` 的 `Unreleased`，写成面向用户的一句话。
- 提交、合并、推 tag 后默认不轮询 CI/CD；用户要求、排查已知失败，或上面两个 macOS 关卡时再查。

## 前后端分层

- **前端不发裸 Redis 命令。** 唯一例外是 CLI 标签页（`redis_execute_cli`）。功能路径走
  `services/values.rs` 的语义化命令或 `services/task.rs` 的任务。`src/api/` 是 Tauri 调用的
  唯一入口，里面**刻意没有**通用的「发一条命令」函数 —— 见 [ipc-contract](doc/backend/ipc-contract.md)「不做」。
- `src/types/ipc.ts` 是 Rust `models.rs` 与 `values.rs`（含 `values/`）的手工镜像，**改后端就要改这里**，没有生成器。
  错误 code 同样手工镜像：`error_codes.rs` 的 `ErrorCode` ↔ `ipc.ts` 的 `ErrorArgsByCode`（登记每个 code 的 `args`），
  新增 code 连同两份词典的 `errors` 一起改。已有的 code 不改名，前端按其中一些分支。
  见 [ipc-contract](doc/backend/ipc-contract.md)「错误」。
- **参数形状按每种类型真实的分页语义设计**：Hash/Set 游标、List/ZSet 下标区间、Stream ID 区间，不做统一抽象。
- **值一律用 `RedisText`**（`text` 与 `base64` 恰好一个非空）；写入参数一律是 base64 字节。
- **key 名同样是字节**：参数是 `keyBase64` / `keysBase64`，读侧是 `RedisText`。前端一进来就换成身份 `KeyId`
  （`lib/redisKey.ts`），比较、去重、传参都用它；显示一律 `keyLabel`，用户输入先过 `textKeyId`。
  见 [key-tree](doc/frontend/key-tree.md)「二进制 key」。
- **截断由后端做并带回 `totalBytes`；`totalBytes` 非空时编辑器必须只读** —— 保存截断值会静默丢数据。
  见 [ipc-contract](doc/backend/ipc-contract.md)「截断契约」。
- **只读属于会话，不属于连接配置。** 前端只认 `ConnectionOpened.readonly`；改完配置要作废该连接
  已开的会话。写命令在 `connection::writable_runtime` 判会话状态，`services/readonly.rs` 的命令名匹配
  **只服务 CLI**。会话是 **DB 级**的，切 DB 等于新开会话。见 [sessions](doc/backend/sessions.md)。
- **集群下 pipeline 必须说明落点**（`executor::PipelineTarget`）：批量写要么按节点分组、要么逐 key。
  打错节点不会出错（redis-rs 跟随 MOVED），但每条命令多一跳，批量的收益全没了；所以验证路由要看服务端的
  `rejected_calls`，不能看结果。分好组也**不能合成一条多 key 命令**（要求同槽位，不只是同节点，CROSSSLOT
  是真报错）。单机测不出来。见 [cluster](doc/backend/cluster.md)。
- **从前缀拼 MATCH 模式必须转义 glob 元字符**（`escapeGlob`），用户手输的模式不转义；
  **批量任务的模式原样发出**。见 [key-tree](doc/frontend/key-tree.md)「前缀生成模式必须转义 glob 元字符」
  与 [tasks](doc/backend/tasks.md)「模式原样」。
- **pipeline 开了 `ignore_errors`**：单条失败是 `Value::ServerError` 那一格，用 `optional_value` 读每一格。
- **连接超时是显式设的**（`connection::REDIS_RESPONSE_TIMEOUT`）；redis-rs 单机默认 500ms、集群默认无超时，
  两边都不能用。Monitor / 订阅走 `open_dedicated_client`，不设响应超时。见 [sessions](doc/backend/sessions.md)「超时」。
- **依赖服务端版本 / 参数 / 模块的功能走能力注册表**（`services/capabilities.rs`），**不按 `redis_version` 判**
  （Valkey 8+ 固定报 7.2.4）。功能连同自己的登记项一起提交；前端只认 `Capability.usable`，前端按
  `CapabilityReason` 出文案（`capabilityReasonText`），不自己判；后端入口 `require`、受保护命令 `guard`。权限不是能力：`NOPERM` 走 `AppError::PermissionDenied`。
  见 [capabilities](doc/backend/capabilities.md)。
- **STRING 保存绝不退回裸 `SET`**（会清 TTL）：`KEEPTTL` 不可用走脚本，脚本也不可用就拒绝。
- **List 按下标删除是 Lua 原子操作**（`DELETE_LIST_ITEM_SCRIPT`），不要拆成 `LSET` + `LREM` 两条。
- **`pickle` 与 `javaSerialize` 不能做成 RoundTrip** —— 禁的是 encode 与实例化，不是解析。
  见 [codec](doc/backend/codec.md)「Readonly 安全边界」。

## 界面文案

- **界面文案一律进 `src/i18n/`，后端只给 code 与参数。** 后端的 `message` 是英文兜底，`detail` 只放服务端与库的原文，
  我们自己判出的原因是 code 加 `args`。代码里写死中文，`npm run check` 的
  `check-i18n.mjs` 直接失败。见 [i18n](doc/frontend/i18n.md)。
- **文案在渲染时取**：`t.xxx` 只写在模板、`computed`、函数体里，不在模块顶层或 setup 的普通 const 里求值。
- 中文词典是源头，英文词典由类型对齐；英文一律 sentence case，术语以 `doc/frontend/i18n.md`「术语表」为准。

## 界面规则

三条硬规则，任何新界面都要遵守，展开见 [visual-language](doc/frontend/visual-language.md)：

1. **Redis 红 `#d6372b` 只用于品牌与危险** —— 品牌标记、只读/生产标识、删除类操作、错误信息。
   任何「强调」语义一律用蓝色 `--accent`。
2. **类型色只出现在三处** —— 树/列表的圆点、标签页的圆点、Key 元信息头的徽标。表格内部不上色。
3. **等宽字体只给数据。** 判据是「这段文字是不是 key 路径的一部分」；连接名是用户起的标签，用界面字体。

其余约定：

- 颜色、尺寸、字号一律走 `styles/tokens.css` 的变量，不要写字面值
- 图标只用 12 / 16 两档，在 `lib/icons.ts` 集中登记后再用
- 树与数据表的行高在 CSS 变量和虚拟化的 JS 常量里各有一份，**改一处要改两处**
- 类名不要起 `.empty` 这类泛化名字，会和别处的同名类撞车
- 会渲染数字的地方配 `font-variant-numeric: tabular-nums`
- 改界面前先读对应的 `doc/frontend/` 专题

## 性能敏感区

Key 树、数据表、Monaco、任务事件流。前两者必须虚拟化，详见
[architecture](doc/architecture.md)「性能敏感区」。

- 装递归类型的 ref（codec 的 `Node` / `CodecChain`、CLI 的 `RedisValue`）**一律 `shallowRef`** ——
  `ref` 会让 `UnwrapRef` 把 TS 类型实例化撑爆（TS2589）
- Monaco 走动态 `import()` 按需装配，不要 `import 'monaco-editor'` 整包
- `redis://task-progress` 是唯一高频频道：条目进 `shallowRef` 数组、逐帧 flush、设环形上限并显示丢弃条数

## Tauri 注意事项

- `src-tauri/capabilities/default.json` **必须存在**。没有它 webview 拿到空 ACL，
  连 `listen()` 都会被拒。`core:window:allow-start-dragging`、
  `allow-start-resize-dragging` 与 `allow-close` 不在 `core:default` 里，缺了自绘标题栏
  拖不动窗口、关不掉窗口，而且不报错、只是没反应。
- `decorations: false`，标题栏与八个缩放热区都是自绘的；关闭按钮关窗即退出进程。
  见 [window](doc/frontend/window.md)。
- `devUrl` 用 `127.0.0.1` 而不是 `localhost`：Windows 上后者常先解析到 `::1`，
  而 vite 只监听 IPv4。

## 环境

主力在 Windows 上开发；Linux 开发机是完整的 KDE Plasma 桌面，不是 WSL / 容器。

- **Linux 的准备**见 [development](doc/development.md)「Linux」：系统包、调试配置。Rust 一律经 rustup 装 ——
  发行版的 cargo 不认 `rust-toolchain.toml`，clippy 结果与 CI 对不上。
- **Linux 的 webview 是 WebKitGTK**：debug 构建里右键「检查元素」是 WebKit Web Inspector，Vue Devtools 用独立版；
  WebKit 特有的问题只能在 Linux 或 Playwright WebKit 上复现。
- 本机 HTTP 代理会拦截对 `127.0.0.1` 的请求并回 503 ——
  用 curl 探测本地服务时记得加 `--noproxy '*'`，否则会把代理的错误当成服务的错误。

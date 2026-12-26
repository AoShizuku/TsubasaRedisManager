# 开发

覆盖：`package.json` 脚本、`scripts/dev/`、`src-tauri/tests/`、各处 `*.test.ts`、`vitest.webkit.config.ts`、`.github/workflows/`、`.github/actions/`、`.vscode/`、`rust-toolchain.toml`、`CHANGELOG.md`

## 常用命令

```sh
npm run dev          # vite dev server（127.0.0.1:1420）
npm run tauri:dev    # 完整桌面应用
npm run build        # vue-tsc -b && vite build，类型错误会让构建失败
npm run check        # 文案检查 + build + vitest + clippy + cargo test（不需要 Redis）
cargo test --manifest-path src-tauri/Cargo.toml

npm run e2e            # 起本地 Redis（单机 + 集群）跑 e2e，跑完保留环境
npm run e2e -- --down  # 拆掉
```

命令在 Windows 与 Linux 上相同，Linux 要先做的准备见「环境」。

## e2e

e2e 测试默认 `#[ignore]`，`npm run check` 必须在没有 Redis 的机器上也能跑。
单元测试喂的是手工构造的 `redis::Value`，而真正会出错的是真实服务端回什么形状：
分页端点、集群路由、字节保真。改动 `services/values.rs`（含 `values/`）或连接层之后跑一次 e2e。

`npm run e2e`（`scripts/dev/e2e.mjs`）除了 Redis 7 单机、集群、带密码实例与 Redis 6，还起一组能力矩阵：Redis 5 / 8、Valkey 8 / 9.2、
KeyDB、Dragonfly（端口与镜像以脚本里的 `MATRIX` 为准），供 `tests/redis_capabilities.rs` 与
`tests/redis_hash_save.rs`（Hash 字段 TTL 在各实现上的保存路径）用。
Valkey 9 的镜像钉到次版本 `9.2-alpine`：引用策略的用例要 9.2 才有的 `XACKDEL` / `XDELEX`，只写主版本时各机器上缓存的次版本不同。
身份字段与能力结论只能对着真实服务端定，见 [backend/capabilities](backend/capabilities.md)。
JSON 的四家实现也在这个矩阵里：Redis 8（自带模块）、Redis Stack 7.2、valkey-bundle、Dragonfly，供 `tests/redis_json.rs` 用
（端口变量 `TEST_REDIS_8_PORT`、`TEST_REDIS_STACK_PORT`、`TEST_VALKEY_BUNDLE_PORT`、`TEST_DRAGONFLY_PORT`）。
Stack 与 valkey-bundle 的模块由镜像的入口脚本加载，所以它们的条目不传启动参数（`args`），关持久化走镜像认的环境变量（`env`）：
换掉启动命令，模块就没了。
其中的 Redis 5 也是老语法的基线：`tests/redis_stream_write.rs` 与 `tests/redis_stream_groups.rs` 凡是两个版本都该成立的用例在 Redis 7 与
Redis 5 上各跑一次——只在新版本上测，会把只有新版本才认的语法（如 `XTRIM MAXLEN = N`）当成通用的放出去。
ACL 场景的用户由测试自己用 `ACL SETUSER … reset` 建、用完删。

脚本是 Node 写的，三个平台共用这一份：Node 本来就是开发前提，不另写 PowerShell 或 bash 版，否则实例矩阵、
测试清单、环境变量要几处同步。容器一律只绑 `127.0.0.1`；集群是一个容器里跑 6 个节点（`scripts/dev/redis-cluster.sh`，
理由见它的头部注释），由 `e2e.mjs` 读出脚本内容直接交给容器的 `sh -c` 执行，不走宿主机 bind mount——
Windows 客户端连 WSL2 原生 dockerd 或远端守护进程时，Windows 盘符路径无法被 Linux 守护进程直接挂载。
先拆旧环境再起新的，用 `docker exec` 轮询每个实例就绪（不靠 sleep 猜），失败的测试二进制汇总后以非零退出；
跑完环境留着，`npm run e2e -- --down` 才拆。

## 测试分层与夹具

| 层 | 跑法 | 管什么 |
|---|---|---|
| 前端单元测试 | `npm test`（`vitest run`），`*.test.ts` 与被测模块同目录；`src/vitest.setup.ts` 把界面语言固定为中文 | 纯函数与 store：codec 解析器、解码链、key 路径、CLI 行编辑、会话 / 任务 / 克隆 store、词典完整性 |
| codec 的 WebKit 运行 | `npm run test:webkit`（`vitest.webkit.config.ts`）：vitest browser mode + Playwright 的无头 WebKit | 同一批 codec 用例在 JSC 上的结果，见下文 |
| Rust 单元测试 | `cargo test`，`#[cfg(test)]` 模块 | 命令拼装、形状转换、任务逻辑，喂手工构造的 `redis::Value` |
| e2e | `npm run e2e`，`src-tauri/tests/` 里 `#[ignore]` 的用例 | 真实服务端的形状，见上一节 |

`npm run check` 跑前端单元测试与 Rust 单元测试。codec 解析器是纯函数、纯字节，PHP 的字节长度语义、
protobuf 的 varint 这类东西**不测必错**，所以前端测试是必需的而不是可选的。

**codec 的用例在 WebKit 里再跑一遍。** `npm test` 跑在 Node（V8）上，而 Linux 的 webview 是 WebKitGTK，
JS 引擎是 JSC。codec 是纯字节逻辑，引擎差异已经出过一次（`protobuf.ts` 头部注释：非规范 NaN 被 JSC 规范化掉），
在 V8 上一条也测不到。Playwright 的 WebKit 与发行版的 WebKitGTK 不是同一个构建，这一层测的是 JSC 这个引擎。

- **跑哪些：** `src/lib/codec/*.test.ts` 与 `src/lib/codecs.test.ts`，与 `npm test` 是同一批文件，不复制、不改写，
  新加的 codec 用例放进这两处就两边都跑。所以这些用例不能用 `node:` 模块与 Node 专有的全局（`Buffer`、`process`）。
- **配置：** `vitest.webkit.config.ts` 合并 `vite.config.ts`，别名、`define` 与 `src/vitest.setup.ts` 照用。
  单独一个文件而不是 `vite.config.ts` 里的 project：默认的 `vitest run` 只认 `vitest.config.*` / `vite.config.*`，
  `npm test` 的用例集合与环境不受影响。浏览器启动时去掉了代理环境变量：Windows 上 Playwright 的 WebKit
  会把发往 127.0.0.1 的请求也交给 `HTTP_PROXY`（见「环境」）。
- **本地**（Windows 上也能跑）：首次先 `npx playwright install webkit`，浏览器下到用户目录的 ms-playwright 缓存；
  之后 `npm run test:webkit`。要先下浏览器，所以不进 `npm run check`。
- **CI：** Linux 那条在五段之后装 WebKit 及其系统依赖（`npx playwright install --with-deps webkit`）再跑它，
  见「CI 与发布」。

`vitest`、`@vitest/browser-playwright`、`playwright` 与 `@msgpack/msgpack` 都是 devDependency（`@msgpack/msgpack`
只在 `msgpack.test.ts` 里当独立实现的对照，见 [frontend/codec-formats](frontend/codec-formats.md)「不用 @msgpack/msgpack 的五条理由」）。
`gen-notices.mjs` 的 npm 侧剔除 `dev` / `devOptional`——构建期工具不进产物，不产生分发义务——所以它们
**不进**许可清单。

**格式的事实要从产生这个格式的实现那里取，不能从自己的理解里取。** 手工构造的夹具会照着实现者的同一个
误解写出来，测试照绿。所以：

- pickle 的夹具是真实 CPython `pickle.dumps()` 吐出的字节，期望值取自同一次运行的 `repr(obj)` 与
  `pickletools.dis`，不是照着实现反推的。反例就在 opcode 表里：`\x90` 是 `ADDITEMS`、`\x91` 是
  `FROZENSET`，与名字的直觉顺序相反——照直觉写的解析器配照直觉写的夹具，测试照绿。
- Java 的夹具由真实 JDK 的 `ObjectOutputStream` 生成，生成器是 `scripts/dev/GenerateJavaCodecFixtures.java`，
  换 JDK 时可以重跑复核。只有损坏输入才由测试改字节构造。
- PHP 的 float 写法在真实 PHP 上实测（`docker run --rm php:{5.6,7.4,8.3}-cli`），见
  [frontend/codec-formats](frontend/codec-formats.md)「float.literal」。
- msgpack 拿 `@msgpack/msgpack` 当独立实现交叉验证。
- Redis 本身同理：单元测试喂的是手工构造的值，服务端真正回什么形状只有 e2e 说得准。

解析器比参考实现更严格的地方要写成用例并注明（例如 pickle 拒绝 `STOP` 之后的尾部字节，而 `pickle.loads`
不管），否则下一个人会照着参考实现把它「修」松。

## CI 与发布

- **CI**（`.github/workflows/ci.yml`）：推送与 PR 在 `windows-latest`、`ubuntu-22.04` 上分步跑 `npm run check`
  的五段（文案检查见 [frontend/i18n](frontend/i18n.md)「检查脚本」），`fail-fast` 关掉，一次推送看全每个平台的问题。
  Linux 那条在五段之后另跑 `npm run test:webkit`（见「测试分层与夹具」），
  排在后面是为了它红的时候不让 clippy 与 cargo test 被跳过。
  开发机是 Windows，`cfg(not(windows))` / `cfg(unix)` 的分支只有 CI 会常规编译与运行。
  Linux 用 `ubuntu-22.04` 而不是 `latest`：与 Linux 出包同一个基线，二进制要求的 glibc 版本由构建机决定。
  Linux 编译 Tauri 要的系统包只列在 composite action `.github/actions/linux-deps` 里，要在 Linux 上编译的工作流
  都引用它、不另列，几处清单不会漂。
  Rust 版本由仓库根的 `rust-toolchain.toml` 钉住，本地与 CI 同版：clippy 开着 `-D warnings`，
  跟随 stable 的话，新版本带来的新 lint 会让没改过的代码突然变红。升级时改这个文件并一起修新 lint。
  不跑 e2e——e2e 要 Docker 起一组 Redis，功能合入 develop 与发版前在本地全量跑。
- **macOS 按需手动触发**：`gh workflow run ci.yml --ref <分支>`（`workflow_dispatch`）时矩阵加上 `macos-latest`，
  三个平台一起跑。macOS 那条是 macOS 专属代码（`cfg(target_os = "macos")`、`tauri.macos.conf.json`、前端的 `isMac` 分支、
  Apple 钥匙串）唯一的编译与单测保障，但 GitHub 的 macOS 机器池高峰期分不出机器，与账号的付费档位无关，
  所以不挂在每次推送上，只在两个时点跑，并且要等到三个平台全绿：
  - 改到 macOS 专属代码的功能分支，推上去、合入 develop 前；
  - 发版快进 main 前，对 develop（见下面的发版步骤）。

  约 15 分钟没分到机器，GitHub 会自动取消 macOS 那条（注解是 `The job was not acquired by Runner of type hosted`），
  整次运行显示为失败。这不是代码的问题，换个时间用 `gh run rerun <run id> --failed` 只重跑它。

  代价是改共享代码碰坏了 macOS 专属的分支，要到下一次手动触发才发现，那时在 develop 上补修。
  Linux 那条已经覆盖 `cfg(unix)`，只在 macOS 上编译的代码很少。
- **发布**（`.github/workflows/release.yml`）：在 main 上推 `v*` tag 触发。guard 校验 tag 落在 main 上、
  且与 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json` 三处版本号一致，
  然后在 Windows 上出 NSIS 安装包，发布为 GitHub Release（0.x 期间标为 pre-release）。
- **分支模型**：`main` 只承载已发布状态，`develop` 是集成分支、须随时可发布，外部 PR 以它为目标。
  新功能在 `feat/<主题>` 上开发，全量 e2e 全绿后 rebase 并快进合入 develop；bugfix 与纯文档直接提交 develop。
  不从 main 拉 hotfix：main 与 develop 一分叉，下次发版就无法快进。
- 发版步骤：
  1. 在 develop 上做 release 提交：按 `Unreleased` 内容定版本号（有新功能升 minor，只有修复升 patch），
     三处版本号一起改；`CHANGELOG.md` 的 `Unreleased` 条目归入 `## [X.Y.Z] - YYYY-MM-DD`，其上留一个空的
     `## [Unreleased]`；
  2. 对该提交跑 `npm run check`、`npm test` 与全量 `npm run e2e`；
  3. 推送 develop，`gh workflow run ci.yml --ref develop` 跑一次带 macOS 的 CI，等三个平台全绿；
  4. main 快进到该提交，在 main 上打 `v<版本>` tag，推送 main 与 tag。
- `.gitattributes` 把会被 Linux 的 sh / bash 执行的文件钉成 LF：工作流的 `run:` 块混进 CR，bash 报
  `$'\r': command not found`；`scripts/dev/*.sh` 在容器或 Unix shell 里执行时，CRLF 会让 sh 报 `set: illegal option -`。

## 许可清单

新增运行时依赖后跑 `node scripts/dev/gen-notices.mjs`，重新生成
`THIRD_PARTY_NOTICES.md` 与 `THIRD_PARTY_LICENSES.txt`。两个文件是生成的，
只有 `MANUAL_NOTES` 那一节手写。devDependency 不进清单。

## 环境

本机 HTTP 代理会拦截对 `127.0.0.1` 的请求并回 503。用 curl 探测本地服务时加
`--noproxy '*'`，否则会把代理的错误当成服务的错误。

### Linux

指完整的桌面会话，不是 WSL 或容器：应用要开 webview 窗口。跑「常用命令」之前先准备下面几样。

- **系统包**：Debian / Ubuntu 上是

  ```sh
  sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev \
    libayatana-appindicator3-dev librsvg2-dev pkg-config libdbus-1-dev
  ```

  即 Tauri 文档列的那组，外加 `pkg-config`（各 `-sys` crate 的 build script 靠它找系统库）与 `libdbus-1-dev`
  （`tao` → `libdbus-sys`）。依赖全走 rustls，不需要 `libssl-dev`。清单以 `.github/actions/linux-deps` 为准，
  CI 与发版装的就是它。其他发行版的包名见 [Tauri 的前置要求](https://v2.tauri.app/start/prerequisites/)。
- **Rust 用 rustup 装**，不用发行版的 `cargo` / `rustc` 包：`rust-toolchain.toml` 只有 rustup 认，发行版自带的 cargo
  会忽略它，clippy 的结果与 CI 对不上。
- **Node.js** 的版本按 `package.json` 的 `engines`，发行版仓库里的通常不够新。
- **Docker**：`npm run e2e` 直接调用 `docker`，不加 `sudo`，当前用户要能直接运行它（在 `docker` 组里，或用 rootless 模式）。
- **调试**：`.vscode/launch.json` 的「Tauri: dev (Linux)」用 CodeLLDB（`vadimcn.vscode-lldb`），Windows 用「Tauri: dev」
  （cpptools 的 `cppvsdbg`）。`type` 不能按平台覆盖，所以是两份配置，共用 `tasks.json` 的 `tauri: dev:prepare`
  （起 vite、编译 debug 二进制）。选 CodeLLDB 而不是 cpptools 的 `cppdbg` + gdb：它自带调试器，不用另装 gdb，
  也直接认 Rust 的标准库类型。
- **前端调试**：debug 构建里右键「检查元素」打开的是 WebKit Web Inspector，不是 Chrome DevTools；
  Vue Devtools 的浏览器扩展装不上，用独立版。纯界面问题仍可以在 Windows 上 `npm run dev` 调，
  WebKit 特有的问题只能在 Linux 或 Playwright WebKit 上复现。

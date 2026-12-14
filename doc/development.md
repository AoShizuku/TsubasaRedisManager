# 开发

覆盖：`package.json` 脚本、`scripts/dev/`、`src-tauri/tests/`、各处 `*.test.ts`、`.github/workflows/`、`.github/actions/`、`rust-toolchain.toml`、`CHANGELOG.md`

## 常用命令

```powershell
npm run dev          # vite dev server（127.0.0.1:1420）
npm run tauri:dev    # 完整桌面应用
npm run build        # vue-tsc -b && vite build，类型错误会让构建失败
npm run check        # 文案检查 + build + vitest + clippy + cargo test（不需要 Redis）
cargo test --manifest-path src-tauri/Cargo.toml

npm run e2e            # 起本地 Redis（单机 + 集群）跑 e2e，跑完保留环境
npm run e2e -- --down  # 拆掉
```

## e2e

e2e 测试默认 `#[ignore]`，`npm run check` 必须在没有 Redis 的机器上也能跑。
单元测试喂的是手工构造的 `redis::Value`，而真正会出错的是真实服务端回什么形状：
分页端点、集群路由、字节保真。改动 `services/values.rs`（含 `values/`）或连接层之后跑一次 e2e。

`npm run e2e`（`scripts/dev/e2e.mjs`）除了 Redis 7 单机、集群、带密码实例与 Redis 6，还起一组能力矩阵：Redis 5 / 8、Valkey 8 / 9、
KeyDB、Dragonfly（端口与镜像以脚本里的 `MATRIX` 为准），供 `tests/redis_capabilities.rs` 与
`tests/redis_hash_save.rs`（Hash 字段 TTL 在各实现上的保存路径）用。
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
理由见它的头部注释），脚本挂进容器执行，所以它钉成 LF（见「CI 与发布」末条）。
先拆旧环境再起新的，用 `docker exec` 轮询每个实例就绪（不靠 sleep 猜），失败的测试二进制汇总后以非零退出；
跑完环境留着，`npm run e2e -- --down` 才拆。

## 测试分层与夹具

| 层 | 跑法 | 管什么 |
|---|---|---|
| 前端单元测试 | `npm test`（`vitest run`），`*.test.ts` 与被测模块同目录；`src/vitest.setup.ts` 把界面语言固定为中文 | 纯函数与 store：codec 解析器、解码链、key 路径、CLI 行编辑、会话 / 任务 / 克隆 store、词典完整性 |
| Rust 单元测试 | `cargo test`，`#[cfg(test)]` 模块 | 命令拼装、形状转换、任务逻辑，喂手工构造的 `redis::Value` |
| e2e | `npm run e2e`，`src-tauri/tests/` 里 `#[ignore]` 的用例 | 真实服务端的形状，见上一节 |

`npm run check` 跑前两层。codec 解析器是纯函数、纯字节，PHP 的字节长度语义、protobuf 的 varint 这类东西
**不测必错**，所以前端测试是必需的而不是可选的。

`vitest` 与 `@msgpack/msgpack` 都是 devDependency（后者只在 `msgpack.test.ts` 里当独立实现的对照，
见 [frontend/codec-formats](frontend/codec-formats.md)「不用 @msgpack/msgpack 的五条理由」）。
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

- **CI**（`.github/workflows/ci.yml`）：推送与 PR 在 `windows-latest`、`ubuntu-22.04`、`macos-latest` 三平台矩阵上
  分步跑 `npm run check` 的五段（文案检查见 [frontend/i18n](frontend/i18n.md)「检查脚本」），`fail-fast` 关掉，
  一次推送看全每个平台的问题。开发机是 Windows，`cfg(not(windows))` / `cfg(unix)` 的分支只有 CI 会常规编译与运行，
  macOS 那条是 macOS 专属代码唯一的编译与单测保障。Linux 用 `ubuntu-22.04` 而不是 `latest`：与 Linux 出包同一个基线，
  二进制要求的 glibc 版本由构建机决定。
  Linux 编译 Tauri 要的系统包只列在 composite action `.github/actions/linux-deps` 里，要在 Linux 上编译的工作流
  都引用它、不另列，几处清单不会漂。
  Rust 版本由仓库根的 `rust-toolchain.toml` 钉住，本地与 CI 同版：clippy 开着 `-D warnings`，
  跟随 stable 的话，新版本带来的新 lint 会让没改过的代码突然变红。升级时改这个文件并一起修新 lint。
  不跑 e2e——e2e 要 Docker 起一组 Redis，功能合入 develop 与发版前在本地全量跑。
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
  3. main 快进到该提交，在 main 上打 `v<版本>` tag，推送 develop、main 与 tag。
- `.gitattributes` 把会被 Linux 的 sh / bash 执行的文件钉成 LF：工作流的 `run:` 块混进 CR，bash 报
  `$'\r': command not found`；`scripts/dev/*.sh` 挂进容器跑，CRLF 时 sh 报 `set: illegal option -`。

## 许可清单

新增运行时依赖后跑 `node scripts/dev/gen-notices.mjs`，重新生成
`THIRD_PARTY_NOTICES.md` 与 `THIRD_PARTY_LICENSES.txt`。两个文件是生成的，
只有 `MANUAL_NOTES` 那一节手写。devDependency 不进清单。

## 环境

本机 HTTP 代理会拦截对 `127.0.0.1` 的请求并回 503。用 curl 探测本地服务时加
`--noproxy '*'`，否则会把代理的错误当成服务的错误。

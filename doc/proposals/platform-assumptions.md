# 去掉 Windows 假设

> 提案。实现后按「落地去向」并入现在时文档，删除本文。

## 为什么单独一份

开发机是 Windows，CI 与出包也只跑 Windows，所以只在 macOS / Linux 上才会走到的分支从来没被常规编译和运行过。
假设分三层：

- **代码里的**（「现状」表）：在 Windows 上表现正常，换到另外两个平台**大多不报错，而是静默失效**：
  按键没反应、拖边没反应、连接列表加载失败只给一句笼统的凭据错误，不说缺的是什么。
- **webview 引擎的**：界面只在 WebView2（Chromium / V8）上调过，Linux 上是 WebKitGTK / JSC。见「WebKitGTK」。
- **出包与开发环境的**：只出 NSIS 安装包，调试配置与脚本只有 Windows 版。见「Linux 出包」「Linux 开发环境」。

这类问题不会自己暴露，只会变成「Mac / Linux 版不好用」。

## 现状

| 位置 | 假设 | macOS | Linux |
|---|---|---|---|
| `useShortcuts.ts`；设置 → 快捷键表、`IdleState.vue`、`TabBar.vue` 菜单项、`TitleBar.vue` 命令面板入口的文案 | 主修饰键是 Ctrl | ⌘B / ⌘W 没反应；文案写着 Ctrl | 正常 |
| `tauri.conf.json`（`decorations: false`）、`TitleBar.vue`、`ResizeHandles.vue` | 窗口按钮在右上角、缩放靠自绘热区 | 没有红绿灯；拖边缩放静默无效 | 正常 |
| `TitleBar.vue` 关闭按钮 → `native_hide_window` | 隐藏后有办法找回窗口 | Dock 图标点了没反应 | 窗口找不回来 |
| `credential_store.rs`、`connection_store.rs` | 系统密钥链总是可用、读取无代价 | 签名变化时可能逐条弹授权 | 没有 Secret Service 时连接列表加载失败 |
| `formatter.rs` | 进程的 `PATH` 就是用户在终端里的 `PATH` | 从 Dock 启动时找不到 Homebrew 装的格式化器 | 视桌面环境而定 |
| `formatter.rs` 的 `resolve_executable` | 解析掉符号链接的路径可以直接拿来启动 | venv 里的 `python` 失效，按 argv[0] 分派的程序跑错 | 同左 |
| `tokens.css` 的 `--ff-ui` / `--ff-mono` | 栈里列的中文字体系统里装着 | 正常（PingFang SC） | 一个都没有，中文字形由 fontconfig 决定 |

关闭按钮那一行**在 Windows 上同样成立**：`window.hide()` 连任务栏按钮一起藏掉，没有托盘、没有单实例，
点了关闭的进程只能去任务管理器里结束。放在这里一起改，因为三个平台的修法不同。

## 快捷键：主修饰键

### 应用命令跟随主修饰键，行编辑键不跟

| 操作 | Windows / Linux | macOS | 理由 |
|---|---|---|---|
| 新建 Key 浏览器 | `Ctrl B` | `⌘B` | 应用命令用主修饰键 |
| 关闭当前标签页 | `Ctrl W` | `⌘W` | 同上 |
| 命令面板（占位） | `Ctrl ⇧ P` | `⌘⇧P` | 同上 |
| 新建命令行 | `` Ctrl ` `` | `` Ctrl ` `` | `` ⌘` `` 是系统的「同一应用的窗口间切换」，不能占 |
| 刷新当前视图 | `F5` | `⌘R`，`F5` 保留 | Mac 键盘的 F 键默认是媒体键 |
| CLI 删词 / 清屏 | `Ctrl W` / `Ctrl L` | 不变 | readline 键在 Mac 终端里也是 Ctrl |

**`⌘W` 在输入框里也关标签页。** Windows 上 `Ctrl W` 在输入框里让位，是因为它同时是 readline 的删词键；
Mac 上 `⌘W` 不是文本编辑键，这个理由不成立。CLI 的删词仍然只认 Ctrl，两者不冲突。

### 平台判定同步完成

新增 `src/lib/platform.ts`，导出 `isMac`，用 `navigator.userAgent` 判定。快捷键在启动时同步注册，
不能等一次 IPC 往返。不引入 `@tauri-apps/plugin-os`：为一个布尔值多一个插件、多一条许可登记，不值。

### 快捷键只登记一处

现在快捷键分散在 `useShortcuts.ts` 与四处文案里，`doc/frontend/tabs.md` 要求「改一处要改两处」。
改为一张快捷键表：`useShortcuts.ts` 按它匹配按键，设置页表格、菜单项的 `shortcut`、空闲页、命令面板入口都从它取文案。
Mac 文案用符号且不加空格（`⌘⇧P`），Windows / Linux 保持现有的 `Ctrl ⇧ P` 写法。

### macOS 原生菜单

Tauri 在没有显式设菜单时会在 macOS 上装默认菜单（`Builder::enable_macos_default_menu` 默认开启），
其中有「关闭窗口 ⌘W」。菜单快捷键和网页的 keydown 谁先拿到要在 Mac 上实测，但不管谁先，
默认菜单的 ⌘W 都和「关闭标签页」打架。所以 macOS 上自建菜单：

- **保留 Edit 菜单。** WKWebView 里输入框的 ⌘C / ⌘V / ⌘X / ⌘A / ⌘Z 靠菜单分发，删掉菜单这些键全部失效。
- **⌘W 换成「关闭标签页」**，菜单项发事件给前端。前端 keydown 不再处理 `metaKey + W`，
  避免菜单和 keydown 各关一个标签页。
- 保留 ⌘Q、⌘H、全屏。

## 窗口外壳

### macOS 用原生窗口框

tao 在 macOS 上的 `drag_resize_window` 直接返回 `NotSupported`，`ResizeHandles.vue` 的 `catch` 把它吞掉了，
所以 Mac 上八个缩放热区按下去什么都不发生。热区盖在窗口边缘，会不会连系统自带的边缘缩放也挡住，要实测。

改为平台配置 `src-tauri/tauri.macos.conf.json`：`decorations: true`、`titleBarStyle: "Overlay"`、
`hiddenTitle: true`，红绿灯位置用 `trafficLightPosition` 对齐标题栏高度。平台配置按 JSON Merge Patch
合并，**数组整体替换**，`app.windows` 是数组，所以 Mac 那份要写出完整的窗口定义；改窗口尺寸、最小尺寸要改两份。

前端按 `isMac` 分支：

- `TitleBar.vue` 不渲染最小化 / 最大化 / 关闭三个按钮，设置按钮保留；左侧给红绿灯留位，宽度进 `tokens.css`。
- `ResizeHandles.vue` 不渲染，缩放交给原生窗口框。
- 拖动沿用 `data-tauri-drag-region`。Overlay 下网页盖住了原生标题栏，双击走的是 drag region 的切换最大化，
  不一定遵守系统设置里「双击标题栏」的选项；要实测，不遵守也能接受。

Windows / Linux 保持自绘。GNOME 的 Wayland 会话本来就不给服务端装饰，`startResizeDragging` 在 GTK 上可用。

### 关闭语义按平台分

| 平台 | 关闭 | 找回 |
|---|---|---|
| macOS | 红灯隐藏窗口，⌘Q 退出 | 点 Dock 图标（处理 `RunEvent::Reopen`）重新显示 |
| Windows / Linux | 退出应用 | 不需要 |

macOS 要拦住红灯触发的 `CloseRequested`（`prevent_close` 后 `hide`），否则窗口真的关掉、Tauri 随之退出。
Windows / Linux 的「关闭到托盘」需要先有托盘，作为单独的需求，不在本文范围；托盘出现之前，关闭就是退出。

## 凭据存储

### 读连接列表就会读密钥链

`connection_store::list_connections` → `summaries` → `secret_presence`：每个连接至少一次
`get_secret(RedisAuth)`，配了 SSH 或哨兵再多一到两次，**任何一次出错整个列表都失败**。
`save_connection` 先 `secret_snapshot` 读全部四个字段，没有密码的连接也一样。

- **Linux：** `keyring` 的 v1 模式在 Linux 上用 Secret Service（`zbus-secret-service-keyring-store`），
  需要会话里运行着 gnome-keyring 或 KWallet。精简的窗口管理器环境、部分发行版的最小安装没有它，
  结果是**连接列表加载失败、任何连接都存不下**，不只是「密码存不了」。
- **macOS：** 每读一个条目就是一次 Keychain 访问。应用签名变化时（未签名的开发构建、ad-hoc 签名、
  更换证书后的更新）系统可能逐条弹「允许访问」，启动时列表有 N 个连接就弹 N 次以上。要在 Mac 上实测。

### 初始化失败会粘住

`keyring::Entry::new`（v1）先把「已初始化」标志置位，再构造平台 store；构造失败时标志不回退，
此后进程里每次调用都返回 `NoDefaultStore`。用户事后启动或解锁了密钥服务，也得重启应用。
zbus store 是否在构造时就连 D-Bus 要在 Linux 上确认；如果是，「应用启动时密钥服务还没起来」也会触发。

### 设计

- **列表不碰密钥链。** 是否存了密码（`has*`）不是秘密，写进连接配置文件。只有打开连接、
  或保存时确实要改某个秘密字段时才访问密钥链；保存只读、写本次改动的字段。用户在系统钥匙串里
  手动删了条目、标志和实际脱节时，连接时按「没存密码」处理并提示。
- **初始化可重试。** 从 `keyring`（v1 便捷层）换成直接依赖 `keyring-core` 和各平台的 store crate，
  初始化由我们自己管：失败不缓存，下次调用重试。`keyring` 自己的文档也建议应用这样做。
  依赖变了要重跑 `gen-notices.mjs`。
- **密钥链不可用不等于连接不可用。** 保存配置照常成功；密码字段提示「系统密钥链不可用，密码不会被保存」，
  并提供「仅本次使用」：密码只随这一次打开连接传给后端，不落盘，也不退回明文存储（见「不做」）。
  `redis_open_connection` 已经接受完整配置，
  但这样打开的会话要能对上存储态连接的 key（改完配置作废已开会话依赖它），具体接法实现时定。
  错误沿用 `connection_store.secret_unavailable`，后端给它加一个标识密钥链实现的参数，词典按参数各出一整句
  （`doc/frontend/i18n.md`「后端的句子」）。平台由后端判，前端不另做 UA 判定；Linux 那句指明需要 gnome-keyring 或 KWallet。

## 格式化器

### GUI 进程的 PATH 不是终端的 PATH

`resolve_executable` 对裸命令名走 `find_executable_in_path`，读的是进程自己的 `PATH`。
macOS 上从 Finder / Dock 启动的应用继承的是 launchd 的最小 `PATH`（`/usr/bin:/bin:/usr/sbin:/sbin`），
没有 `/opt/homebrew/bin`、`/usr/local/bin`、`~/.cargo/bin` 或 npm 全局目录。用户在终端里能跑的 `jq`、`prettier`，
在应用里报 `formatter.executable_not_found`。Linux 视桌面环境而定，`~/.local/bin` 经常不在图形会话的 `PATH` 里。

设计：

- **找不到时的提示说清原因。** 非 Windows 平台上 `formatter.executable_not_found` 的提示写明「图形应用的 PATH
  与终端不同」，建议填绝对路径；平台同样由后端带参数区分。绝对路径现在就支持（`path.is_absolute()` 分支）。
- **macOS 追加 Homebrew 目录。** 在进程 `PATH` 之后、只在 macOS 上追加 `/opt/homebrew/bin` 与 `/usr/local/bin`。
  放在末尾，不改变已有 `PATH` 里同名命令的优先级。

### 解析掉符号链接的路径不能拿来启动

`resolve_executable` 不管走绝对路径还是 `PATH` 查找，最后都经 `canonical_file` 做 `canonicalize`，
`build_process_command` 再拿这个**解析掉符号链接的路径**去 `Command::new`，子进程的 argv[0] 就变了。
Windows 上几乎没有这种用法，所以一直没暴露；unix 上有两类常见程序靠 argv[0] 认自己：

- **Python venv。** `.venv/bin/python` 是指向系统解释器的符号链接，解释器靠可执行文件旁的 `pyvenv.cfg`
  认出 venv。解析后启动的是 `/usr/bin/python3.x`，venv 里装的 `black` 之类全报 `No module named`。
- **多入口程序。** busybox、用符号链接装的 rustup 代理（`cargo -> rustup`）按 argv[0] 决定自己是谁，
  解析后都变成同一个程序。

设计：存在性检查照旧，启动时改用 `std::path::absolute` 的结果（补全成绝对路径、不解析符号链接）。
相对路径仍要补全：设了 `current_dir` 之后，`Command` 怎么解析相对的程序路径是平台相关的。
顺带：`.bat` / `.cmd` 的拒绝现在只按用户给的名字判，指向批处理的符号链接能绕过，改的时候对链接目标也判一次。

同一处还有一点：unix 上查 `PATH` 只看 `is_file`，不看可执行位。`PATH` 靠前的目录里有个同名但不可执行的文件，
就会选中它、启动时报 `formatter.spawn_failed`，而 shell 会跳过它接着找。查找时补上可执行位判断。

### unix 分支需要实际跑一次

`cfg(not(windows))` 的分支（`/bin/sh -c`、临时文件 `0o600`、测试里的 unix 命令变体）写了但没在 unix 上跑过。
由「Linux 开发环境」里的 Linux CI job 常规地跑。超时只杀直接子进程（`execute_prepared` 里的注释）
是三个平台共有的已知限制，不在本文范围。

## 字体：中文字体名

`doc/frontend/visual-language.md`「中文不能穿透等宽栈」靠栈尾的系统黑体接住中文，但栈里列的是
`PingFang SC` 与 `Microsoft YaHei UI`，Linux 上一个都没有。等宽栈里的中文照样穿透到 generic `monospace`，
落到哪个字形全看 fontconfig 的配置，可能是宋体风格的 AR PL UMing 或 Noto Serif CJK。界面栈里的 `"Noto Sans SC"`
是 Google Fonts 的族名，发行版的 `fonts-noto-cjk` 装出来叫 `"Noto Sans CJK SC"`，按名字匹配不上。

那一节说 `<html lang>` 无关，因为栈尾的中文字体先接住了中文；这在 Linux 上不成立。英文界面下 `lang="en"`，
fontconfig 挑 CJK 回退时不知道要简体，可能用日文字形（`Noto Sans CJK JP`）画汉字。

设计：两条栈的 CJK 段各补上 Linux 的族名，排在现有的 Windows / macOS 名字之后，不影响那两个平台：

- `--ff-ui`：`"Noto Sans CJK SC"`、`"WenQuanYi Micro Hei"`
- `--ff-mono`：`"Noto Sans Mono CJK SC"`、`"Noto Sans CJK SC"`、`"WenQuanYi Micro Hei Mono"`

显式写出简体族名之后，`lang` 又轮不到了。这几个字体都没装时仍回落到 fontconfig，那是用户环境的事，
不往包里塞字体（`doc/frontend/visual-language.md`「不做」）。

## WebKitGTK

Linux 上的 webview 是 WebKitGTK，JS 引擎是 JSC。下面几处不是代码里写死了 Windows，而是只在 WebView2 上调过。

### NVIDIA 闭源驱动白屏

WebKitGTK 的 DMABUF 渲染器在 NVIDIA 闭源驱动上常见整窗白屏或黑屏。规避办法是启动前设
`WEBKIT_DISABLE_DMABUF_RENDERER=1`，但第一次打开就白屏的用户不会知道这个变量。

设计：`main.rs` 第一行（任何线程起来之前）判断：`/proc/driver/nvidia/version` 存在、且用户自己没设这个变量时，
替他设上。只在 Linux、只在 NVIDIA 闭源驱动上做。

### 界面缩放

界面缩放是在根元素上写 CSS `zoom`（`settings.ts` 的 `setZoom`）；`native_set_zoom_factor` 只校验后原样返回，
webview 自身的缩放没用上。CSS `zoom` 下的坐标语义各引擎历来不一致（Chromium 128 才把它标准化），
Monaco 在 `zoom ≠ 1` 时的点击命中与光标定位只在 Chromium 上验证过，要在 Linux 上实测。
有偏差就改用 webview 自身的缩放（`WebviewWindow::set_zoom`），由 `native_set_zoom_factor` 承担；
那样三个平台一起换，Windows 也要回归。

### 分数缩放

GTK3 不支持分数缩放。Wayland 会话开了 125% / 150% 时，合成器按整数倍渲染再缩放，文字发虚。
这是上游限制，代码里修不了，写进已知限制。

### 性能基线

Key 树、数据表、Monaco、任务事件流（`doc/architecture.md`「性能敏感区」）的虚拟化参数与逐帧 flush
都是对着 WebView2 定的。WebKitGTK 的滚动与合成通常更慢，没有硬件加速时更明显。要在 Linux 上用同样的数据量
（大库全量加载、长列表滚动、`redis://task-progress` 满速）重新量一遍，不够再按平台调参数。

### 前端单测测不到 JSC

codec 是纯字节逻辑，JSC 的差异已经出过一次：`protobuf.ts` 头部注释里写的，非规范 NaN 会被 JSC 规范化掉。
但 `npm test` 跑在 Node（V8）上，JSC 的差异一条也测不到。给 codec 的用例加一组 vitest browser mode +
Playwright WebKit 的运行，跑同一批用例；Playwright 的 WebKit 在 Windows 上也能跑。两者都是 devDependency，不进许可清单。

## Linux 出包

### 构建机与支持范围

`release.yml` 只有 `build-win`。加一个 Linux job，出 deb 与 rpm（`--bundles deb,rpm`）。

- Tauri v2 依赖 `webkit2gtk-4.1`，支持范围是 Ubuntu 22.04+ / Debian 12+ 及同代发行版，更老的不支持。
- 二进制要求的 glibc 版本由构建机决定，所以 runner 钉 `ubuntu-22.04`，不用 `ubuntu-latest`。

### AppImage 先不出

deb / rpm 只声明依赖系统里的 WebKitGTK、GTK，不分发它们。AppImage 会把 WebKitGTK、GTK、GLib、libsoup、
GStreamer 等系统库打进包里，这些以 LGPL 为主，分发就要随附许可并提供源码获取方式。`gen-notices.mjs` 只读
cargo metadata 与 package-lock，**看不到这些系统库**，清单会静默漏掉，这正是 `CLAUDE.md`「硬约束：来源与许可」
要防的事。AppImage 等能从产物里列出所带的库并登记许可之后再出。Rust 侧的 Linux crate 已经在清单里
（脚本按所有平台列），不用另做。

## Linux 开发环境

- **系统包：** Tauri 文档列的那组（Debian 系：`libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev
  libayatana-appindicator3-dev librsvg2-dev`），外加 `pkg-config` 与 `libdbus-1-dev`（`tao` → `libdbus-sys`）。
  依赖全走 rustls，`libssl-dev` 不需要。
- **工具链：** 用 rustup。`rust-toolchain.toml` 只有 rustup 认，发行版自带的 cargo 会忽略它，clippy 结果与 CI 对不上。
- **CI：** `ci.yml` 加一个 `ubuntu-22.04` job，跑与 Windows job 相同的五段。这是 `cfg(not(windows))` / `cfg(unix)`
  分支第一次被常规编译（clippy 开着 `-D warnings`）和运行（formatter 的 unix 测试变体），第一次大概率要修一轮。
  这一步排在本文其他改动之前：后面每一项的 unix 分支都靠它守。
- **调试配置：** `.vscode/launch.json` 的「Tauri: dev」是 `cppvsdbg` 加 `.exe` 路径，只能在 Windows 上用。
  补一份 Linux 的（CodeLLDB，或 cpptools 的 `cppdbg` + gdb）。
- **前端调试：** debug 构建里右键「检查元素」打开的是 WebKit Web Inspector，不是 Chrome DevTools；
  Vue Devtools 的浏览器扩展装不上，用独立版。纯界面问题仍可以在 Windows 上 `npm run dev` 调，
  WebKit 特有的问题只能在 Linux 或 Playwright WebKit 上复现。
- **e2e：** Linux 上不会为了跑测试去装 `pwsh`。`e2e.ps1` 移植成 Node 脚本 `scripts/dev/e2e.mjs`
  （`npm run e2e`，`npm run e2e -- --down` 拆环境），三个平台共用一份，替换掉 `e2e.ps1`：Node 本来就是开发前提，
  `scripts/dev/` 里的其他工具也是 `.mjs`。不另写 bash 版，否则实例矩阵、测试清单、环境变量要两处同步。
  单容器集群（`redis-cluster.sh`）的设计在 Linux 原生 Docker 上同样成立。
- **文档：** `CLAUDE.md` 与 `doc/development.md` 的命令块和「环境」一节都只写了 Windows，Linux 的写法并列补上。

## 落地去向

| 内容 | 并入 |
|---|---|
| 快捷键表、主修饰键规则、macOS 菜单 | `doc/frontend/tabs.md`（已覆盖 `useShortcuts.ts`），同时去掉「改一处要改两处」 |
| 窗口外壳、关闭语义 | 新建 `doc/frontend/window.md`，覆盖 `TitleBar.vue`、`ResizeHandles.vue`、`tauri.macos.conf.json`、`lib.rs` 的窗口事件 |
| 凭据存储 | 新建 `doc/backend/credentials.md`，覆盖 `credential_store.rs`、`connection_store.rs` 的秘密读写 |
| 格式化器的 PATH、启动路径、可执行位 | 写进 `formatter.rs` 的代码注释；只涉及可执行文件解析这一组函数，不单独成文 |
| 字体栈的 Linux 族名、`lang` 在 Linux 上的作用 | `doc/frontend/visual-language.md`「中文不能穿透等宽栈」 |
| NVIDIA 白屏的规避 | 写进 `main.rs` 的代码注释 |
| 界面缩放的实现方式 | 写进 `settings.ts` 的 `setZoom` 注释 |
| 支持的发行版、分数缩放 | `README.md`「已知限制」 |
| 性能基线 | `doc/architecture.md`「性能敏感区」 |
| codec 的 WebKit 测试 | `doc/development.md`「测试分层与夹具」 |
| Linux 出包、AppImage 的许可前提 | `doc/development.md`「CI 与发布」「许可清单」 |
| Linux 开发环境、Linux CI job | `doc/development.md`「常用命令」「CI 与发布」「环境」；`CLAUDE.md`「常用命令」「环境」；`README.md`「构建」 |
| `e2e.ps1` 换成 `npm run e2e` | 引用处一并改：`CLAUDE.md`、`CONTRIBUTING.md`、`doc/development.md`、`doc/backend/capabilities.md`、`doc/backlog.md` |

新文档登记进 `doc/README.md` 的「代码路径 → 文档」对照表。

## 验证

- **CI：** Linux job 与 Windows job 同时全绿。它是下面各项 unix 分支的前提。
- **前端单测：** 快捷键表在两种平台下的匹配与文案（`isMac` 可注入）；Mac 上 `⌘W` 在输入框里生效，CLI 的 `Ctrl W` 仍然删词。
  codec 的用例在 Playwright WebKit 下全绿。
- **后端单测：** 用 `MemoryCredentialStore` 的故障变体验证：密钥链全部报错时，列表与无密码连接的保存都成功；
  初始化失败后再次调用会重试。`cfg(unix)` 下：经符号链接启动的脚本打印的 `$0` 是链接路径；
  `PATH` 里靠前的不可执行同名文件被跳过。
- **实机：** Mac 上检查红绿灯、原生缩放、⌘C / ⌘V、⌘W、Dock 找回窗口、签名变化后的授权弹窗次数；
  Linux 上在没有 Secret Service 的会话里打开应用、保存连接、使用「仅本次使用」。Linux 另查：
  - NVIDIA 闭源驱动下首次启动不白屏；
  - `zoom ≠ 1` 时 Monaco 的点击与光标位置；
  - 中英文两种界面下，等宽列里的中文都是黑体、简体字形；
  - 大库全量加载与长列表滚动，对比 Windows 的同一组数据；
  - `npm run e2e` 全绿；Windows 上同样跑一遍，跑的测试与原 `e2e.ps1` 一致；
  - deb 在 Ubuntu 22.04、rpm 在 Fedora 上安装启动，设置 → 关于的「查看全文」能打开许可文本。

## 不做

- **密钥链不可用时自动退回明文。** 后端分不清「这台机器没有密钥服务」和「暂时用不了」（服务比应用晚起、
  钥匙串没解锁、用户关掉了解锁框），自动回退会让本来有密钥链的用户因为一次暂时的失败，把密码永久留在明文文件里，
  而且自己不知道。由用户主动选择的明文存储是另一回事，记在 `doc/backlog.md`「其他」。
- **启动时执行登录 shell 读取 `PATH`**（`$SHELL -l -c 'echo $PATH'`）。它会跑用户的 rc 文件，
  慢的 rc 拖慢启动，有副作用的 rc 在每次启动时都执行一遍。
- **macOS 上把 `` Ctrl ` `` 改成 `` ⌘` ``。** 会占用系统的窗口切换键。
- **Linux 上无条件关掉 DMABUF 渲染器。** 回退路径更慢，不为 NVIDIA 闭源驱动这一种配置拖慢所有 Linux 用户。

# 去掉 Windows 假设

> 提案。实现后按「落地去向」并入现在时文档，删除本文。进度见「实施清单」。

## 为什么单独一份

开发机是 Windows，CI 与出包也只跑 Windows，所以只在 macOS / Linux 上才会走到的分支从来没被常规编译和运行过。
假设分三层：

- **代码里的**（「现状」表）：在 Windows 上表现正常，换到另外两个平台**大多不报错，而是静默失效**：
  按键没反应、拖边没反应、连接列表加载失败只给一句笼统的凭据错误，不说缺的是什么。
- **webview 引擎的**：界面只在 WebView2（Chromium / V8）上调过，Linux 上是 WebKitGTK / JSC。见「WebKitGTK」。
- **出包与开发环境的**：只出 NSIS 安装包，调试配置与脚本只有 Windows 版。见「CI」「出包」「Linux 开发环境」。

这类问题不会自己暴露，只会变成「Mac / Linux 版不好用」。

**没有 Mac 实机。** macOS 上的改动靠 CI 的 macOS 那条保证编译与单测，行为按设计实现，
发版说明标明未经实机验证，靠用户反馈校正（「验证」）。

## 现状

| 位置 | 假设 | macOS | Linux |
|---|---|---|---|
| `useShortcuts.ts`；设置 → 快捷键表、`IdleState.vue`、`TabBar.vue` 菜单项、`TitleBar.vue` 命令面板入口的文案 | 主修饰键是 Ctrl | ⌘B / ⌘W 没反应；文案写着 Ctrl | 正常 |
| `tauri.conf.json`（`decorations: false`）、`TitleBar.vue`、`ResizeHandles.vue` | 窗口按钮在右上角、缩放靠自绘热区 | 没有红绿灯；拖边缩放静默无效 | 正常 |
| `TitleBar.vue` 关闭按钮 → `native_hide_window` | 隐藏后有办法找回窗口 | Dock 图标点了没反应 | 窗口找不回来 |
| `credential_store.rs`、`connection_store.rs` | 系统密钥链总是可用、读取无代价 | 签名变化时逐条弹授权 | 没有 Secret Service 时连接列表加载失败 |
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
| 命令面板（占位） | `Ctrl ⇧ P` | `⇧⌘P` | 同上 |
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
Mac 文案用符号且不加空格，修饰键按 Apple 的惯例 ⌃ ⌥ ⇧ ⌘ 排列（`⇧⌘P`，与原生菜单一致），Windows / Linux 保持现有的 `Ctrl ⇧ P` 写法。

### macOS 原生菜单

Tauri 在没有显式设菜单时会在 macOS 上装默认菜单（`Builder::enable_macos_default_menu` 默认开启），
其中有「关闭窗口 ⌘W」，和「关闭标签页」打架。所以 macOS 上自建菜单：

- **保留 Edit 菜单。** WKWebView 里输入框的 ⌘C / ⌘V / ⌘X / ⌘A / ⌘Z 靠菜单分发，删掉菜单这些键全部失效。
- **⌘W 换成 File 菜单里的「关闭标签页」。** 前端 keydown 不再处理 `metaKey + W`：菜单和 keydown 谁先拿到这个键
  没有实机可测，只让菜单处理，不管谁先都只关一个标签页。
- 保留 ⌘Q、⌘H、全屏。

**菜单在前端建。** 菜单文案是界面文案，要进 `src/i18n/`、跟着界面语言切换。后端只调
`enable_macos_default_menu(false)` 关掉默认菜单（这个方法不分平台，对其他平台无效），不加命令；
前端用 `@tauri-apps/api/menu` 建菜单并 `setAsAppMenu()`：

- `src/api/menu.ts` 把一份纯数据的菜单描述转成 `Menu` / `Submenu` / `PredefinedMenuItem` / `MenuItem`，
  Tauri 调用仍然只在 `src/api/`。
- `src/components/shell/useAppMenu.ts` 只在 `isMac` 时启用，在函数体里从 `t` 取文案生成描述，`locale` 变化时整份重建。
  「关闭标签页」的 `action` 直接关当前标签页，不经后端事件。
- 预置项（复制、粘贴、隐藏、退出等）显式传 `text`：它们的默认文字是写死的英文，不跟系统语言。
  词典加一个 `menu` 分组，「隐藏 / 退出」带产品名参数。
- `core:default` 已含 `core:menu:default`，其中有 `allow-set-as-app-menu`，`capabilities/default.json` 不用改。

代价是前端跑起来之前（启动的几百毫秒）没有菜单，那时也没有能输入的地方。

## 窗口外壳

### macOS 用原生窗口框

tao 在 macOS 上的 `drag_resize_window` 直接返回 `NotSupported`，`ResizeHandles.vue` 的 `catch` 把它吞掉了，
所以 Mac 上八个缩放热区按下去什么都不发生。

改为平台配置 `src-tauri/tauri.macos.conf.json`：`decorations: true`、`titleBarStyle: "Overlay"`、
`hiddenTitle: true`，红绿灯位置用 `trafficLightPosition` 对齐标题栏高度。平台配置按 JSON Merge Patch
合并，**数组整体替换**，`app.windows` 是数组，所以 Mac 那份要写出完整的窗口定义；改窗口尺寸、最小尺寸要改两份。

前端按 `isMac` 分支：

- `TitleBar.vue` 不渲染最小化 / 最大化 / 关闭三个按钮，设置按钮保留；左侧给红绿灯留位，宽度进 `tokens.css`。
- `ResizeHandles.vue` 不渲染，缩放交给原生窗口框。热区会不会挡住系统自带的边缘缩放，这个问题随之不存在。
- 拖动沿用 `data-tauri-drag-region`。Overlay 下网页盖住了原生标题栏，双击走的是 drag region 的切换最大化，
  不一定遵守系统设置里「双击标题栏」的选项，接受。

Windows / Linux 保持自绘。GNOME 的 Wayland 会话本来就不给服务端装饰，`startResizeDragging` 在 GTK 上可用。

### 关闭语义按平台分

| 平台 | 关闭 | 找回 |
|---|---|---|
| macOS | 红灯隐藏窗口，⌘Q 退出 | 点 Dock 图标（处理 `RunEvent::Reopen`）重新显示 |
| Windows / Linux | 退出应用 | 不需要 |

- **macOS**：在 `on_window_event` 里拦住红灯触发的 `CloseRequested`（`prevent_close` 后 `hide`），否则窗口真的关掉、
  Tauri 随之退出。`RunEvent::Reopen` 只在 `App::run` 的回调里收得到，所以 `lib.rs` 从 `Builder::run`
  改成 `Builder::build` 加 `App::run`。
- **Windows / Linux**：关闭按钮改为 `getCurrentWindow().close()`，最后一个窗口关掉后 Tauri 退出进程；
  `capabilities/default.json` 补 `core:window:allow-close`（不在 `core:default` 里）。`native_hide_window` 与
  `src/api/native.ts` 的 `hideWindow` 随之没有调用方，删除。走 `close()` 而不是新加一条退出命令，是让关闭经过
  `CloseRequested`：以后要在关闭前拦一下（比如还有任务在跑），有地方接。

「关闭到托盘」需要先有托盘，作为单独的需求，不在本文范围；托盘出现之前，关闭就是退出。

## 凭据存储

### 读连接列表就会读密钥链

`connection_store::list_connections` → `summaries` → `secret_presence`：每个连接至少一次
`get_secret(RedisAuth)`，配了 SSH 或哨兵再多一到两次，**任何一次出错整个列表都失败**。
`save_connection` 先 `secret_snapshot` 读全部四个字段，没有密码的连接也一样。

- **Linux：** `keyring` 的 v1 模式在 Linux 上用 Secret Service（`zbus-secret-service-keyring-store`），
  需要会话里运行着 gnome-keyring 或 KWallet。精简的窗口管理器环境、部分发行版的最小安装没有它，
  结果是**连接列表加载失败、任何连接都存不下**，不只是「密码存不了」。
- **macOS：** 每读一个条目就是一次钥匙串访问。钥匙串按签名认应用，签名一变就逐条弹「允许访问」。
  macOS 包只做 ad-hoc 签名（「macOS：未签名的通用包」），每个版本签名都不同，所以这是**每次更新后**必然发生的：
  列表有 N 个连接，启动时就弹 N 次以上。

### 初始化失败会粘住

`keyring::Entry::new`（v1）先把「已初始化」标志置位，再构造平台 store；构造失败时标志不回退，
此后进程里每次调用都返回 `NoDefaultStore`。用户事后启动或解锁了密钥服务，也得重启应用。
zbus store 的 `Store::new` 在构造时就经 `Service::new` 连 D-Bus，所以「应用启动时密钥服务还没起来」同样会粘住。

### 是否存了密码记在配置里

是否存了密码（`has*`）不是秘密。连接配置（`StoredConnectionConfig`）加一个可缺省的 `savedSecrets`，
四个布尔值对应四个 `SecretField`。字段缺省表示「旧版本写的，还不知道」，不另设文件版本号。

- **列表与编辑**：有 `savedSecrets` 就直接用，不碰密钥链。缺省的条目按旧逻辑读一次密钥链：成功就补上，
  整份列表处理完统一写回一次；失败的那条按「没存密码」显示、保持缺省，下次再补，**不让整个列表失败**。
  只发过 Windows 包，旧配置都在 Windows 上，第一次启动就能补全。在列表里写文件不会和保存打架：
  `connection_store_*` 都是同步命令，Tauri 在主线程上逐个执行。
- **打开**：标志为假的字段不读；缺省的条目照旧全读。标志为真、密钥链里却没有（用户在系统钥匙串里手动删了）时，
  报 `connection_store.secret_missing`（参数是字段），交给「仅本次使用」的密码框。不按「没存密码」继续连：
  那样用户看到的是 NOAUTH 或 SSH 认证失败，原因被藏住了。打开时不回写标志：`redis_open_stored_connection`
  是异步命令、不在主线程上，写文件会和保存竞争；用户重新填密码保存时，标志自然更正。
- **保存**：每个秘密字段先判成「新值 / 清除 / 不动」，整段 SSH 或哨兵配置去掉算清除。「不动」不碰密钥链、沿用标志；
  标志为假时「清除」也不碰；只有要留回滚值时才读那一个字段。写入顺序照旧：先写带新标志的配置，再写秘密，
  失败就恢复改过的秘密并回滚配置。SSH「密码或私钥至少一个」的校验改按判定结果与标志算。
  缺省标志的旧条目被保存时，先按旧逻辑补齐「不动」字段的标志。
- **删除**：只删标志为真的字段，没存过密码的连接删除时不碰密钥链。
- 旧格式迁移（`migrate_legacy_connections`）经 `save_connection` 写入，自动带上标志。

### 初始化可重试

从 `keyring`（v1 便捷层）换成直接依赖 `keyring-core` 和三个平台 store crate，初始化由我们自己管。
`keyring` 自己的文档也建议应用这样做。依赖变了要重跑 `gen-notices.mjs`。

- **凭据名不能变**，否则一升级就「密码全丢」。v1 层做的事只有三步：平台 store 的 `Store::new()`（默认配置）、
  设为默认 store、`Entry::new(service, user)`。所以只要下面三件事不变，名字就逐字节相同：
  - 同一组 crate、同一主版本、同样的 feature：`windows-native-keyring-store`、`apple-native-keyring-store`（`keychain`）、
    `zbus-secret-service-keyring-store`（`crypto-rust`），现在都已在 `Cargo.lock` 里；
  - 用 `Store::new()` 的默认配置。Windows 上目标名是 `{user}.{service}`，即
    `{连接 key}:{字段}.com.tsubasa.redismanager.connection`；
  - service 名与 account 名的拼法不变。

  用一条 `cfg(windows)` 单测钉住：随机连接 key 经 `KeyringCredentialStore` 写入，再用 store 的显式 `target`
  修饰符按字面目标名读回、删除。谁改了 store 配置或拼法，它就红。
- **不用 keyring-core 的全局默认 store**，自己持有：加锁的静态变量，为空时构造，构造失败不缓存、下次调用重试；
  取条目用 `store.build(service, account, None)`。缓存与重试写成接受构造函数的小结构，测试注入先失败后成功的构造函数。
  `KeyringCredentialStore` 仍是零大小类型，`commands/` 里的调用处不用改。
- 操作报 `NoStorageAccess` / `PlatformFailure` 时也丢掉缓存的 store，下次重建：Linux 上密钥服务重启后不用重启应用。
  这两类与初始化失败一起归为 `connection_store.secret_unavailable`，其余照旧是读 / 写 / 删失败。
  前端靠这个区分决定要不要提供「仅本次使用」。

### 密钥链不可用不等于连接不可用

- **保存**：只有 `secret_unavailable` 这一类降级：配置照常保存，相关标志置假，返回值改为 `{ summary, unsavedSecrets }`，
  前端提示「系统密钥链不可用，密码不会被保存」。其余写入失败照旧回滚并报错。不退回明文存储（见「不做」）。
- **仅本次使用**：`redis_open_stored_connection` 加可选参数 `transientSecrets`（四个可选字段），不走
  `redis_open_connection`：会话本来就挂在存储态连接的 key 上，「改完配置作废已开会话」照常成立。
  后端在 `AppState` 里按连接 key 记住它们：进程内有效、不落盘，该连接被保存或删除时清掉。这样切 DB
  （等于新开会话）不用再输一遍，秘密也不进前端状态。前端打开连接遇到 `secret_unavailable` 或 `secret_missing`
  时弹密码框，带上 `transientSecrets` 重试。
- **文案**：`secret_unavailable` 加一个标识密钥链实现的参数（`windows` / `macos` / `secret-service`），
  词典按参数各出一整句（`doc/frontend/i18n.md`「后端的句子」）。平台由后端判，前端不另做 UA 判定；
  Linux 那句指明需要 gnome-keyring 或 KWallet。新增的 `secret_missing` 同样在两份词典里登记。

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
由「CI」的 Linux 与 macOS 两条常规地跑。超时只杀直接子进程（`execute_prepared` 里的注释）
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
Playwright WebKit 的运行，跑同一批用例（`npm run test:webkit`）；Playwright 的 WebKit 在 Windows 上也能跑，
CI 在 Linux 那条上跑。codec 的用例不依赖 `node:` 模块，可以原样搬进浏览器模式。
两者都是 devDependency，不进许可清单。

## CI

`ci.yml` 改为 `windows-latest` / `ubuntu-22.04` / `macos-latest` 三平台矩阵（macOS 手动触发，见下），每条跑相同的五段。

- 这是 `cfg(not(windows))` / `cfg(unix)` 分支第一次被常规编译（clippy 开着 `-D warnings`）和运行
  （formatter 的 unix 测试变体），第一次大概率要修一轮。
- macOS 那条是 macOS 专属代码（窗口事件、`isMac` 分支、Homebrew 目录、Apple 钥匙串 store）唯一的编译与单测保障。
  但 macOS runner 排队常要几十分钟，所以推送与 PR 只跑 Windows 与 Linux，macOS 由 `workflow_dispatch` 手动触发：
  改到 macOS 专属代码的分支合入 develop 前、发版快进 main 前各跑一次（`doc/development.md`「CI 与发布」）。
  下面「初始化可重试」「macOS 外壳」「多平台出包」都改到 macOS 专属代码，合入前要跑。
- Linux 的系统包（见「Linux 开发环境」）抽成 composite action `.github/actions/linux-deps`，CI 与发版共用，两处不会漂。

这一步排在本文其他改动之前：后面每一项的非 Windows 分支都靠它守。

## 出包

### 全部出包成功才发布

`release.yml` 现在由 `build-win` 自己创建 Release。改为：

```
guard ─┬─ build-win   (windows-latest) ─┐
       ├─ build-linux (ubuntu-22.04)  ──┼─ publish (ubuntu-latest)
       └─ build-mac   (macos-latest)  ──┘
```

- 三个 build job 只出包、改成无空格的名字、上传为 Actions 制品，权限只读；只有 `publish` 有 `contents: write`。
- `publish` 下载全部制品、生成 `SHA256SUMS.txt`，沿用现有的「已存在就 `--clobber` 上传，否则创建」。
- **任一平台出包失败就不发布**，不会出现附件只有一部分的 Release。偶发失败用「Re-run failed jobs」重跑。
- 加 `workflow_dispatch` 触发：手动运行时只跑三个 build job、留下制品，不发布。没有 Mac 实机，
  出包配置只能这样在发版前先走一遍。
- 产物名：`TsubasaRedisManager-<版本>-x64-setup.exe`、`…-amd64.deb`、`…-x86_64.rpm`、`…-universal.dmg`。
  deb / rpm 各用发行版自己的架构叫法。
- Release 说明补上 Linux 的支持范围与 macOS 包的打开方式（见下）。

### Linux：deb 与 rpm

- 出 deb 与 rpm（`--bundles deb,rpm`）。
- Tauri v2 依赖 `webkit2gtk-4.1`，支持范围是 Ubuntu 22.04+ / Debian 12+ 及同代发行版，更老的不支持。
- 二进制要求的 glibc 版本由构建机决定，所以 runner 钉 `ubuntu-22.04`，不用 `ubuntu-latest`。

### AppImage 先不出

deb / rpm 只声明依赖系统里的 WebKitGTK、GTK，不分发它们。AppImage 会把 WebKitGTK、GTK、GLib、libsoup、
GStreamer 等系统库打进包里，这些以 LGPL 为主，分发就要随附许可并提供源码获取方式。`gen-notices.mjs` 只读
cargo metadata 与 package-lock，**看不到这些系统库**，清单会静默漏掉，这正是 `CLAUDE.md`「硬约束：来源与许可」
要防的事。AppImage 等能从产物里列出所带的库并登记许可之后再出。Rust 侧的 Linux crate 已经在清单里
（脚本按所有平台列），不用另做。

### macOS：未签名的通用包

- `--target universal-apple-darwin --bundles dmg`，一个包同时覆盖 Apple Silicon 与 Intel。构建前 `rustup target add`
  两个目标；不写进 `rust-toolchain.toml`，那会让每台开发机都装上用不到的目标。
- **没有 Apple Developer 账号，不签名、不公证**，只做 ad-hoc 签名（`tauri.macos.conf.json` 的
  `bundle.macOS.signingIdentity: "-"`）：Apple Silicon 不运行完全没签名的代码。
- 由此带来的限制写进 `README.md`「已知限制」与 Release 说明：
  - 下载的包会被 Gatekeeper 拦下，要在「系统设置 → 隐私与安全性」里选「仍要打开」，或去掉应用的 `com.apple.quarantine` 属性；
  - 每次更新后，打开连接时每个存过的密码会再弹一次钥匙串授权（「读连接列表就会读密钥链」）；
  - 包没有经过实机验证。

## Linux 开发环境

- **系统包：** Tauri 文档列的那组（Debian 系：`libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev
  libayatana-appindicator3-dev librsvg2-dev`），外加 `pkg-config` 与 `libdbus-1-dev`（`tao` → `libdbus-sys`）。
  依赖全走 rustls，`libssl-dev` 不需要。CI 与发版经 `.github/actions/linux-deps` 共用这一份清单。
- **工具链：** 用 rustup。`rust-toolchain.toml` 只有 rustup 认，发行版自带的 cargo 会忽略它，clippy 结果与 CI 对不上。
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

## 验证

- **CI：** 三个平台全绿。它是下面各项非 Windows 分支的前提。
- **前端单测：** 快捷键表在两种平台下的匹配与文案（`isMac` 可注入）；Mac 上 keydown 不处理 `⌘W`，CLI 的 `Ctrl W` 仍然删词。
  菜单描述在两种语言下文案齐全，含「关闭标签页 ⌘W」。codec 的用例在 Playwright WebKit 下全绿。
- **后端单测：** 用 `MemoryCredentialStore` 的故障变体验证：密钥链全部报错时，列表、无密码连接的保存与删除都成功；
  缺省标志的旧配置被回填；标志为真而条目缺失时报 `secret_missing`；`secret_unavailable` 类失败时保存降级，其余失败回滚；
  初始化失败后再次调用会重试。`cfg(windows)` 下：凭据目标名与 `keyring` v1 逐字相同。`cfg(unix)` 下：经符号链接启动的脚本打印的
  `$0` 是链接路径；`PATH` 里靠前的不可执行同名文件被跳过。
- **升级：** 用当前发布版存一个带密码的连接，覆盖安装新版后不用重输密码直接连上。
- **出包：** `workflow_dispatch` 跑通三个 build job；deb 在 Ubuntu 22.04、rpm 在 Fedora 上安装启动，
  设置 → 关于的「查看全文」能打开许可文本。
- **Linux 实机：** 在没有 Secret Service 的会话里打开应用、保存连接、使用「仅本次使用」，切 DB 不再问密码。另查：
  - NVIDIA 闭源驱动下首次启动不白屏（有这类机器时）；
  - `zoom ≠ 1` 时 Monaco 的点击与光标位置；
  - 中英文两种界面下，等宽列里的中文都是黑体、简体字形；
  - 大库全量加载与长列表滚动，对比 Windows 的同一组数据；
  - `npm run e2e` 全绿；Windows 上同样跑一遍，跑的测试与原 `e2e.ps1` 一致。
- **macOS（无实机）：** CI 只能证明编译、clippy 与单测通过。下面这些按设计实现，等用户反馈：
  红绿灯位置与标题栏对齐、原生缩放、⌘C / ⌘V、⌘W 只关一个标签页、菜单文案随语言切换、Dock 找回窗口、
  Gatekeeper 放行后能启动、「查看全文」、Homebrew 装的格式化器能找到、更新后的钥匙串授权次数。

## 落地去向

| 内容 | 并入 |
|---|---|
| 快捷键表、主修饰键规则、macOS 菜单 | `doc/frontend/tabs.md`（已覆盖 `useShortcuts.ts`，补上 `useAppMenu.ts`、`src/api/menu.ts`），同时去掉「改一处要改两处」 |
| 窗口外壳、关闭语义 | 新建 `doc/frontend/window.md`，覆盖 `TitleBar.vue`、`ResizeHandles.vue`、`tauri.macos.conf.json`、`lib.rs` 的窗口事件、`capabilities/default.json` 的 `allow-close` |
| 凭据存储：标志与回填、初始化重试、降级与「仅本次使用」 | 新建 `doc/backend/credentials.md`，覆盖 `credential_store.rs`、`connection_store.rs` 的秘密读写、`AppState` 里的临时秘密 |
| 格式化器的 PATH、启动路径、可执行位 | 写进 `formatter.rs` 的代码注释；只涉及可执行文件解析这一组函数，不单独成文 |
| 字体栈的 Linux 族名、`lang` 在 Linux 上的作用 | `doc/frontend/visual-language.md`「中文不能穿透等宽栈」 |
| NVIDIA 白屏的规避 | 写进 `main.rs` 的代码注释 |
| 界面缩放的实现方式 | 写进 `settings.ts` 的 `setZoom` 注释 |
| 支持的发行版、分数缩放、macOS 包未签名带来的三条限制 | `README.md`「已知限制」 |
| 性能基线 | `doc/architecture.md`「性能敏感区」 |
| codec 的 WebKit 测试 | `doc/development.md`「测试分层与夹具」 |
| 三平台 CI、`linux-deps`、多平台出包与 `publish`、`workflow_dispatch` 试跑、AppImage 的许可前提 | `doc/development.md`「CI 与发布」「许可清单」 |
| Linux 开发环境 | `doc/development.md`「常用命令」「环境」；`CLAUDE.md`「常用命令」「环境」；`README.md`「构建」 |
| `e2e.ps1` 换成 `npm run e2e` | 引用处一并改：`CLAUDE.md`、`CONTRIBUTING.md`、`doc/development.md`、`doc/backend/capabilities.md`、`doc/backlog.md` |

新文档登记进 `doc/README.md` 的「代码路径 → 文档」对照表。指向本文的引用（`ci.yml` 头部注释、`doc/backlog.md`「其他」）
在对应的改动里一并改掉。

## 实施清单

每项一个 `feat/` 分支，代码与它在「落地去向」里的文档同一个提交，合入 develop 按 `CLAUDE.md`「分支、提交与发布」的关卡。
标「直接提交」的是修复，直接进 develop。完成一项勾一项，全部勾完删除本文。

依赖：「先行」合入后，其余各项的非 Windows 分支才有 CI 守着。「可并行」各项互不依赖。「凭据存储」的前两项可以并行，
第三项在它们之后。「macOS 外壳」用到「可并行」里的快捷键表与 `isMac`。「出包」排在凭据存储与 macOS 外壳之后合入：
早出的 Mac 包会带着已知问题（每次启动逐条弹钥匙串授权、拖边缩放与 ⌘W 失效）。

### 先行

- [x] **三平台 CI**（`feat/ci-matrix`）：`.github/actions/linux-deps`；`ci.yml` 改三平台矩阵、改头部注释；
  修第一轮暴露的非 Windows 编译、clippy 与测试问题。
  完成：三个平台全绿。

### 可并行

都能在 Windows 上开发与验证。

- [x] **快捷键表**（`feat/shortcut-table`）：`src/lib/platform.ts` 与快捷键表；`useShortcuts.ts` 按表匹配，Mac 上不处理 `⌘W`；
  设置页、`IdleState.vue`、`TabBar.vue`、`TitleBar.vue` 的快捷键文案改从表取。
  完成：两种平台下的匹配与文案单测；CLI 的 `Ctrl W` 仍删词。
- [ ] **关闭即退出**（`feat/close-quits`）：Windows / Linux 部分的「关闭语义按平台分」；删除 `native_hide_window` 与 `hideWindow`。
  完成：Windows 上点关闭后进程退出。
  进度：已合入 develop；待 Windows 上实际点一次关闭。
- [ ] **格式化器**（`feat/formatter-unix`）：「格式化器」一节全部：启动路径、可执行位、Homebrew 目录、批处理判链接目标、
  `formatter.executable_not_found` 的平台参数。
  完成：新增的 `cfg(unix)` 测试在 Linux 与 macOS 上通过。
  进度：已合入 develop，Linux 通过；待 CI 的 macOS 那条。
- [ ] **Linux 开发环境**（`feat/linux-dev-env`）：`scripts/dev/e2e.mjs` 与 `npm run e2e`，删除 `e2e.ps1` 并改引用；
  `.vscode/launch.json` 的 Linux 配置；各处命令块与「环境」补 Linux 写法。
  完成：Windows 上跑的测试集合与原脚本一致、全绿；Linux 上全绿。
  进度：已合入 develop，Windows 上测试集合一致、全绿；待 Linux 实机。
- [x] **codec 的 WebKit 测试**（`feat/codec-webkit`）：browser mode + Playwright WebKit、`npm run test:webkit`，
  CI 的 Linux 那条运行。
  完成：codec 用例在 WebKit 下全绿。
- [x] **字体栈**（直接提交）：两条栈补 Linux 族名。

### 凭据存储

- [ ] **标志与回填**（`feat/credential-flags`）：「是否存了密码记在配置里」。
  完成：列表、保存、删除不依赖密钥链的单测；旧配置回填；`secret_missing`。
- [ ] **初始化可重试**（`feat/keyring-core`）：「初始化可重试」，重跑 `gen-notices.mjs`。
  完成：Windows 目标名单测、重试单测；升级实测。
- [ ] **降级与仅本次使用**（`feat/transient-secrets`）：「密钥链不可用不等于连接不可用」，前两项合入后开始。
  完成：降级与回滚的单测；Linux 无 Secret Service 会话的实测。

### macOS 外壳

- [ ] **窗口与菜单**（`feat/macos-shell`）：`tauri.macos.conf.json` 的窗口定义；`TitleBar.vue` / `ResizeHandles.vue` 的 `isMac` 分支与红绿灯留位；
  `lib.rs` 改 `build` + `run`，处理 `RunEvent::Reopen` 与 `CloseRequested`；关掉默认菜单，`src/api/menu.ts` 与 `useAppMenu.ts`，
  词典加 `menu` 分组。
  完成：CI 的 macOS 那条全绿；菜单描述单测。实机项留给用户反馈（「验证」）。

### 出包与 Linux 收尾

- [ ] **多平台出包**（`feat/release-multiplatform`）：「出包」一节全部，含 `README.md`「已知限制」。
  完成：`workflow_dispatch` 试跑产出 exe / deb / rpm / dmg；deb、rpm 实机安装启动。
- [ ] **NVIDIA 白屏**（直接提交）：`main.rs` 的环境变量规避。
  完成：有 NVIDIA 闭源驱动的机器时实测首次启动不白屏。
- [ ] **Linux 实测**：「验证」里 Linux 实机的其余各项。缩放或性能有偏差，再按「界面缩放」「性能基线」各开分支改。

## 不做

- **密钥链不可用时自动退回明文。** 后端分不清「这台机器没有密钥服务」和「暂时用不了」（服务比应用晚起、
  钥匙串没解锁、用户关掉了解锁框），自动回退会让本来有密钥链的用户因为一次暂时的失败，把密码永久留在明文文件里，
  而且自己不知道。由用户主动选择的明文存储是另一回事，记在 `doc/backlog.md`「其他」。
- **启动时执行登录 shell 读取 `PATH`**（`$SHELL -l -c 'echo $PATH'`）。它会跑用户的 rc 文件，
  慢的 rc 拖慢启动，有副作用的 rc 在每次启动时都执行一遍。
- **macOS 上把 `` Ctrl ` `` 改成 `` ⌘` ``。** 会占用系统的窗口切换键。
- **Linux 上无条件关掉 DMABUF 渲染器。** 回退路径更慢，不为 NVIDIA 闭源驱动这一种配置拖慢所有 Linux 用户。
- **菜单由后端建、文案由前端推过去。** 多一条命令只为传文案，菜单的动作还要再经事件回到前端；
  用 JS 菜单 API 在前端建，文案、语言切换与动作都在一处。
- **部分平台出包失败仍发布。** Release 上附件缺一部分，用户分不清是这个平台不支持还是出了错；失败的平台重跑即可。

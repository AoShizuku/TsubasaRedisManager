# 标签页

覆盖：`src/stores/tabs.ts`、`src/components/shell/TabBar.vue`、`src/components/shell/useShortcuts.ts`、`src/lib/shortcuts.ts`、`src/lib/platform.ts`、`src/components/dialogs/SettingsDialog.vue`（快捷键表格）、`src/components/main/IdleState.vue` 与 `src/components/shell/TitleBar.vue`（快捷键文案）、`src/components/main/MainArea.vue`（`renderKey`）、`src/components/shell/StatusBar.vue`（内存读数入口）、`src/components/cli/`、`src/lib/lineEdit.ts`、`src/components/sidebar/Sidebar.vue` 与 `src/components/sidebar/KeyTree.vue`（搜索态的「在 Key 浏览器中查看」）、`src/lib/keyTree.ts`（`searchBoxBrowserPattern`）

主区标签页有六种（`TabKind`）：key、Key 浏览器、CLI、Monitor、订阅、内存分析。
key 标签页从树或表格里点出来，其余五种都要有明确的来路。

## 入口：标签栏的 `+` 菜单

```
┌──────────────────────────────┐
│ 新建标签页                    │
│ ⊞  Key 浏览器         Ctrl B │
│ >_ 命令行             Ctrl ` │
│ ⚡ Monitor                   │
│ 🔔 订阅 (Pub/Sub)            │
│ ──────────────────────────── │
│ 📊 内存分析                   │
│ ──────────────────────────── │
│ ⬇  导出…                      │
│ ⬆  导入…                      │
│ ──────────────────────────── │
│ 新标签页作用域  prod-east / db0 │
└──────────────────────────────┘
```

| 菜单项 | 快捷键 | 后端 |
|---|---|---|
| Key 浏览器 | `Ctrl B` | `redis_scan_keys`；分析模式下逐 key `redis_get_key_meta` |
| 命令行 | `` Ctrl ` `` | `redis_execute_cli` |
| Monitor | — | `redis_start_monitor` |
| 订阅 (Pub/Sub) | — | `redis_start_subscription` |
| 内存分析 | — | `redis_start_memory_analysis` |
| 导出… | — | 不开标签页，弹导出对话框，预填模式 `*`；任务 `redis_start_export_keys` |
| 导入… | — | 不开标签页，弹导入对话框；任务 `redis_start_import_keys` / `redis_start_import_commands` |

导出与导入不是标签页，放进这个菜单是因为它们同样需要「当前在哪个库」这个作用域，而菜单底部正写着它；
更窄的范围从树的右键或 Key 浏览器的勾选条进去，见 [import-export](import-export.md)「入口」。

菜单项以 `TabBar.vue` 为准。快捷键列是 Windows / Linux 的写法，按键与 macOS 的写法见「快捷键」。

**为什么是 `+` 菜单**：这是浏览器与 VS Code 的通用心智模型——`+` 就是「新建点什么」，用户不需要学；
而且它一次解决全部入口，不用为每个功能在界面上另找位置。

## 上下文入口：从树里带着上下文进去

光有 `+` 的问题是，Key 浏览器打开后是个全库视图，用户还得自己敲 MATCH 模式。顺的流程是从树里带着上下文进去：

| 触发 | 行为 |
|---|---|
| 右键 **DB 行** →「在 Key 浏览器中打开」 | 作用域 = 该 DB，MATCH `*` |
| 右键 **namespace**（含紧凑合并行的单个段）→「在 Key 浏览器中打开」 | MATCH 由该前缀拼出（`matchPatternFor`），如 `cache:page:*` |
| 搜索态下点搜索框尾部的图标，或搜索「已达上限」行里的「在 Key 浏览器中查看」 | MATCH 就是这次搜索的模式（含前缀作用域），如 `*order*`、`user:*order*` |
| 右键 **DB 行** →「命令行」 | 在该 DB 上开 CLI |
| 点状态栏的内存读数 | 打开 Key 浏览器，打开分析模式并按内存降序 |

第二条让紧凑合并行的**分段命中**有了第二个用武之地：右键 `cache:page` 的 `cache` 段，就能把 `cache:*`
下的全部 key 拉进表格按内存排序。**树负责定位，表格负责分析，两者用同一个前缀串起来。**
前缀拼模式时要转义 glob 元字符，见 [key-tree](key-tree.md)「前缀生成模式必须转义 glob 元字符」。

第三条接住「搜出几千个 key，想按内存排一下」：树负责找，表格负责比。两个入口取模式的来源不同，
都是为了让「界面上写的模式就是真正执行的模式」：

- **搜索框尾部的按钮**只在搜索态出现，按输入框此刻的内容重算模式（`searchBoxBrowserPattern`，与搜索本身
  同一个 `scopedSearchPattern`），不读 `Session.pattern`：搜索有防抖，刚改完词、新任务还没起时后者还是旧词的模式，
  紧挨着输入框的按钮却打开旧模式。tooltip 里写的就是点下去要打开的模式。词空且无前缀作用域时不出现——
  那是正在清空、马上回浏览态，给一个 `*` 只会误导。
- **「已达上限」行**陈述的是树里正在显示的那批结果，读 `Session.pattern`：那批结果正是它扫出来的
  （`startSearch` 改模式与清空结果是同一步）。它与输入框只在防抖窗口里错开，那时眼前仍是旧词的结果，
  打开旧模式才与看到的一致。

模式在 Key 浏览器的输入框里原样显示、可以改。这两个入口**不开分析模式、不按内存排序**：`analysisMode`
是全局设置，顺手打开会带到之后每一个 Key 浏览器；要排就在工具条上打开分析模式、点内存列。

第五条是廉价的高价值细节：内存读数是唯一一眼能看到「库有多大」的地方，让它可点，就是排查大 key 的最短路径。
注意分析模式是全局设置（`analysisMode`），从这里打开之后，之后新开的 Key 浏览器也是开着的。

## 预览页与驻留页

逛一遍 keyspace 会攒下二十个标签页，然后一个个关——这是最烦人的一段体验。按 VS Code 的 preview tab 模型解决：

| 动作 | 结果 |
|---|---|
| 单击树里的 key、Key 浏览器的一行、精确命中行 | **预览页**，标题斜体 |
| 双击树里的 key / 表格行 | 驻留页 |
| 双击标签页本身 | 预览页转正 |
| 右键 key →「打开」 | 驻留页 |
| 标签页右键 →「固定此标签页」 | 转正 |
| `+` 菜单、快捷键、右键菜单开的非 key 标签页 | 一律驻留 |

**全局只有一个预览页**：再单击别的 key 就地换内容，标签在栏里的位置不动。同一个（会话, key）已经开着时
直接切过去；这次是驻留打开就顺手转正。规则顺序见 `tabs.ts` 的 `open`。

双击不需要延时区分单双击：第一下已经开出预览页，`dblclick` 再把同一个标签转正。

预览页是就地换内容的（id 不变、key 变），所以主区的渲染 key 必须带上内容，不能只用标签 id，
理由写在 `MainArea.vue` 的 `renderKey` 旁。

主区只挂活动标签页，切走就卸载。要跨切换保留的视图状态因此记在 `Tab` 对象上，不在组件里——
目前只有 STRING 查看器的模式（`stringMode`，见 [bitmap-mode](bitmap-mode.md)「入口与模式切换」）。
预览页换 key 时整体替换 `Tab`（`open`），这类状态随之清空，不会串到下一个 key 上。

### 写入即转正

对该 key 的写操作成功后（改值、改 TTL、重命名）自动转正。判据是「你对它动过手」：
既然改了，多半还要回来看，不该被下一次单击顶掉。

- **刷新按钮不算**——那只是看看。
- **批量操作不算。** 批量改的是一个范围，碰巧覆盖了开着的预览页时只刷新它的读数（keyspace 版本号），
  不动标签状态：把一个你没碰过的预览页转正会莫名其妙。

### 标签页右键菜单

关闭 / 关闭其他 / 关闭右侧 / 全部关闭，预览页额外多一项「固定此标签页」。中键点标签页也是关闭。

`Ctrl W`（macOS 上是 `⌘W`）关闭当前标签页，输入框里的规则见「快捷键」。

## 标签标题带作用域

非 key 标签页的标题是 **`类型 · 作用域`**，如 `Key 浏览器 · db0`、`CLI · prod-east / db0`。
SCAN 本身按连接 + DB 隔离，同时开 `prod-east / db0` 和 `staging / db3` 两个浏览器是常见需求，标题不带作用域会分不清。

- 作用域取短形式（`shortScope`）：只开着一个连接时 `db0` 已经无歧义，省下宽度；开着多个连接时带上连接名；
  集群只有连接名。悬停提示给完整形式（`scopeLabel`）。
- 截断时先压作用域、保住类型词：`CLI · analytics-se…` 可读，`Key 浏览…` 不可读。标签宽度上限以 `layout.css` 的 `.tab` 为准。
- key 标签页的标题就是 key 名（等宽，`keyLabel`），作用域在悬停提示里；二进制 key 的悬停提示注明「二进制」。
  标签页记的是 key 的身份 `KeyId`，不是显示文本，见 [key-tree](key-tree.md)「二进制 key」。
- 标题不存进 `Tab`：类型词（`kindLabel`）、作用域（`shortScope` / `scopeLabel`）都在渲染时取，
  会话已经不在时作用域显示「已断开」。切换界面语言后，已开的标签页标题随之变化，
  见 [i18n](i18n.md)「文案必须在渲染时取」。

## 新标签页继承当前作用域

`+` 菜单底部常驻显示「新标签页作用域 prod-east / db0」，避免在 A 连接的上下文里开出连到 B 连接的 CLI——
这类误操作在只读 / 生产库场景下代价很高，事后还很难发现。

作用域是侧栏当前选中项所属的会话，没有选中项时用活动会话（`sessions.selected` → `sessions.activeSessionId`）。
会话是 DB 级的（[backend/sessions](../backend/sessions.md)「会话是 DB 级的」），所以「选中项所属的会话」就是它最近的那个 DB。
快捷键走同一条规则。一个会话都没开时不新建，提示先在左侧打开一个数据库。

**作用域跟着当前标签页走**：切到某个标签页时，活动会话随之切到它的会话，属于别的会话的树选中项被清掉（`tabs.activate`）。
否则从 `prod / db0` 的 key 切到 `staging / db3` 的 CLI 之后，状态栏、搜索框、`+` 菜单的作用域还停在 db0，
下一个新标签页就开到错误的库上去了。这里只改作用域，不滚动、不展开、不动树。

## 快捷键

快捷键只登记一处：`lib/shortcuts.ts` 的 `SHORTCUTS`。`useShortcuts.ts` 按它匹配按键（`matchShortcut`），
设置 → 快捷键的表格、`+` 菜单与标签页右键菜单项的 `shortcut`、空闲页、标题栏的命令面板入口都从它取文案。
加一个全局快捷键：表里加一条，`useShortcuts.ts` 的 `createShortcutHandler` 接上动作；要在设置页列出的，
词典 `settings.shortcuts` 里加同名的动作名（`ListedShortcutId` 缺了就过不了类型检查）。

树的方向键与 CLI 借的 readline 键是组件自己接的局部键（`KeyTree.vue`、`CliTab.vue`），表里登记的只是它们的文案，
全局那层不匹配它们。

### 应用命令跟随主修饰键，行编辑键不跟

| 操作 | Windows / Linux | macOS | 理由 |
|---|---|---|---|
| 新建 Key 浏览器 | `Ctrl B` | `⌘B` | 应用命令用主修饰键 |
| 关闭当前标签页 | `Ctrl W` | `⌘W` | 同上 |
| 命令面板（占位） | `Ctrl ⇧ P` | `⇧⌘P` | 同上 |
| 新建命令行 | `` Ctrl ` `` | `` ⌃` `` | `` ⌘` `` 是系统的「同一应用的窗口间切换」，不能占 |
| 刷新当前视图 | `F5` | `⌘R`、`F5` | Mac 键盘的 F 键默认是媒体键 |
| CLI 删词 / 清屏 | `Ctrl W` / `Ctrl L` | `⌃W` / `⌃L` | readline 键在 Mac 的终端里也是 Ctrl |

表里的修饰键（`Modifier`）分两种：`primary` 是主修饰键，Windows / Linux 上是 Ctrl、macOS 上是 ⌘；
`ctrl` 是字面的 Ctrl，两个平台一样。

- **修饰键要对得上。** 多按一个 Shift、Alt 或另一个平台的修饰键都不算；Alt 一律不能按着，Windows 上 AltGr 就是 Ctrl + Alt。
- **F5 不看修饰键。** 带修饰键的 F5 在 WebView2 里是整页重新加载，前端状态全丢，不如都当成刷新当前视图。
- **没做成就不拦。** 一个会话都没开时 `Ctrl B` / `` Ctrl ` `` 只提示、没有活动会话时 F5 不刷新，这两种情况都不拦按键的默认行为。
- **文案**：Windows / Linux 每个键一个键帽、之间空一格（`Ctrl ⇧ P`）；macOS 用符号、整个组合不加空格（`⇧⌘P`），
  修饰键按 Apple 的惯例 ⌃ ⌥ ⇧ ⌘ 排列，与原生菜单上显示的一致。
  设置页把键帽分开排（`shortcutCaps`），菜单项等处是一行文字（`shortcutLabel`）。

### 输入框里

- `Ctrl B`（macOS 上 `⌘B`）不抢键；`` Ctrl ` `` 照常生效。
- `Ctrl W` 不关标签页，但照样拦下默认行为：webview 对 `Ctrl W` 的默认动作是关掉整个窗口。让位是因为它同时是 readline 的删词键。
  CLI 输入框自己接管 `Ctrl W` 删词并 `stopPropagation`，到不了挂在 window 上的 `useShortcuts`。

### macOS 的 ⌘W 交给原生菜单

前端 keydown 不处理 `⌘W`（表里的 `mac.menu`，`matchShortcut` 不认它），表里登记它只为文案：菜单和 keydown
谁先拿到这个键没法保证，只让菜单处理，不管谁先都只关一个标签页。⌘W 不是文本编辑键，Windows 上 `Ctrl W`
在输入框里让位的理由对它不成立，所以设置页上它没有「输入框内不生效」；CLI 的删词只认 Ctrl，两者不冲突。

自建的「关闭标签页」菜单还没有（`doc/proposals/platform-assumptions.md`「macOS 原生菜单」），在那之前 macOS 上的
`⌘W` 落到 Tauri 默认菜单的「关闭窗口」。

### 平台判定

`lib/platform.ts` 的 `isMac` 按 `navigator.userAgent` 同步判定：快捷键在启动时同步注册，等不了一次 IPC 往返。
`lib/shortcuts.ts` 里带平台差异的函数都收一个 `mac` 参数、默认 `isMac`，单测两个平台各跑一遍。

## 只读会话下的差异

只读会话下 Key 浏览器、Monitor、订阅、内存分析、导出**照常可用**——它们都是读操作。
`+` 菜单里置灰的只有「导入…」，并在 title 里说明原因（该连接为只读模式），而不是默默不响应。

## CLI 标签页

CLI 是**请求 / 响应，不是 PTY**：`redis_execute_cli` 收一整行文本，回一个结果。
没有 ANSI、没有伪终端、没有行编辑器，所以界面是回显区 + 原生 `<input>`（`CliTab.vue`），
不是终端模拟器——用 xterm.js 还得自己实现一遍 readline，白费。

- 整行由后端解析，引号规则见 `services/cli.rs`；前端不拆参数。
- 借了 readline 手指记得最牢的几个键：↑ / ↓ 翻历史、Ctrl+W 删词（`lib/lineEdit.ts`）、
  Ctrl+L 清屏。这是为了顺手，不是要把行编辑器补回来。
- 回包里的值是 CLI 专用的 `RedisValue` 形状，功能路径的 `RedisText` 不在这里出现。
- 只读会话的拦截走 `services/readonly.rs` 的命令名匹配，见
  [backend/sessions](../backend/sessions.md)「只读属于会话」。
- 不能改会话的连接状态：`SELECT`、`MULTI`、`SUBSCRIBE`、`CLIENT REPLY OFF`、`AUTH` 这类命令不论会话是否只读
  都被后端拒绝，错误行就是 `redis.cli_command_rejected` 的那句话（写明后果与去处），前端不另做分支。
  CLI 开在哪个 DB、以哪个用户连上，就一直是那个，见 [backend/sessions](../backend/sessions.md)「CLI 不能改会话的连接状态」。
- 阻塞命令（`BLPOP`、`XREAD BLOCK` 等）由后端换专用连接执行，等待期间别的标签页不受影响；超时须有限且
  不超过 300 秒，见同文「阻塞命令走专用连接」。等待中的这一个 CLI 标签页照常是忙态。
- 回显区是普通列表：不虚拟化，也没有条数上限，清屏才释放。

## 不做

- **为每个非 key 功能在界面上另找入口位置。** `+` 菜单一处解决，上下文入口只是带着前缀的捷径。
- **多个预览页。** 预览页的意义就是「随时会被下一次单击顶掉」，全局只有一个。
- **批量操作转正预览页。** 见「写入即转正」。
- **侧栏随当前标签页滚动定位。** 切标签页只同步作用域，不动树。
- **xterm.js / 任何终端模拟器**，理由见「CLI 标签页」。
- **macOS 上把 `` Ctrl ` `` 改成 `` ⌘` ``。** 会占用系统的窗口切换键。
- **为平台判定引入 `@tauri-apps/plugin-os`。** 为一个布尔值多一个插件、多一条许可登记，而且要等一次 IPC 往返。

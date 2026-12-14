# 窗口外壳

覆盖：`src-tauri/tauri.conf.json`（`app.windows`）、`src-tauri/capabilities/default.json`（`core:window:*`）、`src-tauri/src/lib.rs`（运行事件）、`src/components/shell/TitleBar.vue`、`src/components/shell/ResizeHandles.vue`、`src/App.vue`（`is-maximized`）、`src/styles/layout.css`（`.win`、`.rsz-*`、`.titlebar`、`.wctl`）、`src/api/native.ts`（窗口）、`src-tauri/src/commands/native.rs`（`native_minimize_window`、`native_toggle_maximize`）

窗口关掉了系统装饰（`tauri.conf.json` 的 `decorations: false`），标题栏、窗口按钮、缩放边框都由网页自己画。
系统窗口框本来给的东西因此要逐项补回来：拖动、双击最大化、拖边缩放、最小化 / 最大化 / 关闭。

## 权限

自绘外壳用到的窗口 API 有三个不在 `core:default` 里，要在 `capabilities/default.json` 单独放行：

| 权限 | 谁用 | 缺了会怎样 |
|---|---|---|
| `core:window:allow-start-dragging` | 拖动区（`data-tauri-drag-region`） | 标题栏拖不动 |
| `core:window:allow-start-resize-dragging` | `ResizeHandles.vue` | 拖边缩放无效 |
| `core:window:allow-close` | 关闭按钮（`closeWindow`） | 点关闭没反应 |

三个缺了都不报错，界面上只是没反应，所以加窗口操作时先查它在不在 `core:default` 里。
双击最大化用的 `allow-internal-toggle-maximize`、读最大化状态用的 `allow-is-maximized` 在 `core:default` 里。

## 标题栏

`TitleBar.vue`，高度 `--h-title`。左边是品牌（图标 + 产品名），中间是命令面板的占位入口，右边是设置与三个窗口按钮（`.wctl`）。

- **拖动区是 `.titlebar` 与 `.brand` 自身。** 按下拖动、双击切换最大化都由 Tauri 注入的脚本处理，不经我们的代码。
  `data-tauri-drag-region` 不带值时只认**直接按在这个元素上**的按下：子元素要么自己也带上属性，
  要么 `pointer-events: none` 让按下落到父元素上（`.brand-icon` 就是这样）。按钮、链接这类可点击元素不带属性时挡住拖动，
  所以点窗口按钮不会拖窗口。
- **最大化状态由标题栏同步。** 挂载时读一次 `isMaximized()`，之后每次 `onResized` 重读，经 `v-model:maximized` 交给 `App.vue`：
  它决定最大化按钮的图标与提示，以及 `.win.is-maximized` 下隐藏缩放热区。
- **窗口按钮都经 `src/api/native.ts`。** 最小化、最大化是后端命令（`native_minimize_window`、`native_toggle_maximize`），
  关闭是窗口 API 的 `close()`（`closeWindow`），理由见「关闭即退出」。

## 缩放热区

`decorations: false` 连系统的缩放边框一起去掉了，不补的话窗口只能靠最大化改变尺寸。
`ResizeHandles.vue` 沿四边四角铺八个固定定位的热区（`.rsz-*`），左键按下时调 `startResizeDragging(方向)`，之后交给系统。

- 热区的宽度是命中率与遮挡之间的取舍：太窄按不中，太宽会挡住贴边的滚动条。数值与理由在 `layout.css` 的 `.rsz` 处。
- 窗口最大化时整组隐藏（`.win.is-maximized .rsz`）。
- 调用失败静默忽略：浏览器里跑 `npm run dev` 时没有 Tauri 运行时。

## 关闭即退出

标题栏的关闭按钮关掉窗口，最后一个窗口关掉后 Tauri 退出进程。应用没有托盘，也没有单实例：
窗口一旦不在，用户就没有办法回到这个进程。所以关闭只能是退出，隐藏窗口等于留下一个只能去任务管理器结束的进程。

- **走 `close()`，不加一条退出命令。** `close()` 与系统发起的关闭一样，先发 `CloseRequested`，没人拦才销毁窗口；
  直接退出（`AppHandle::exit`）会绕过它。以后要在关闭前拦一下（比如还有任务在跑，先问一句），
  在 `CloseRequested` 上接，标题栏按钮与系统发起的关闭都会经过那里。
- **现在没有任何地方拦。** 后端不处理 `CloseRequested`；`lib.rs` 用 `Builder::run`，不处理运行事件，
  `RunEvent::ExitRequested` 也就没有 `prevent_exit`。两处任何一处加了拦截，关闭就不再等于退出。
- 还在跑的任务（导入导出、批量操作、Monitor、订阅）随进程一起结束，关闭前不提示。
- 要 `core:window:allow-close`，见「权限」。

## 不做

- **关闭按钮隐藏窗口。** 没有托盘与单实例，隐藏后找不回来。「关闭到托盘」要先有托盘，是单独的需求。
- **新加一条退出命令。** 绕过 `CloseRequested`，关闭前就没有地方拦。

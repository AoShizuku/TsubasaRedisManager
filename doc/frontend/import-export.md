# 导入与导出

覆盖：`src/components/dialogs/ExportDialog.vue`、`src/components/dialogs/ImportDialog.vue`、`src/lib/transfer.ts`、`src/stores/ui.ts`（`ExportTarget`、`ImportTarget`）、`src/api/native.ts`（`pickSavePath`、`pickOpenPath`）、`src/styles/overlay.css`（`.transfer-*`）；入口：`src/components/shell/TabBar.vue`、`src/components/sidebar/KeyTree.vue`、`src/components/browser/KeyBrowserTab.vue`（「导出…」）

导出把一组 key 写成文件，导入把文件写回库里。两者都是任务（`export_keys`、`import_keys`、`import_commands`），
对话框只负责选范围、选文件、说清后果；文件格式、计数口径、取消语义见 [backend/tasks](../backend/tasks.md)「导出」「导入 Key」。
骨架照批量对话框办理（[batch](batch.md)）：modal、危险写在按钮上、一启动就关、结果归 toast。

## 作用范围

导出用批量对话框同一个组件 `KeyScopePicker`：「已选中的 N 个 Key」或「匹配模式」，规则见 [batch](batch.md)「作用范围」。
模式原样发出，只 trim 不补 `*`（[backend/tasks](../backend/tasks.md)「模式原样」）。

**导出不试算。** 模式下写「数量未知」，按钮只写「导出」；显式列表的数量确定，按钮写「导出 N 个 Key」。
试算是完整跑一遍 SCAN，批量操作肯付这个代价，是因为数错了会删掉或改掉不该动的东西；导出是读，
数字只是好奇，犯不着把扫描跑两遍。真跑完之后 toast 里的数字是准的。

导入没有作用范围：改动哪些 key 在读完文件之前谁也不知道，所以 `ImportTarget` 只有会话。

## 文件

文件一律经系统对话框选（`pickSavePath` / `pickOpenPath`，官方 dialog 插件），组件不直接 import 插件——
`src/api/` 是 Tauri 调用的唯一入口（[architecture](../architecture.md)「目录职责」）。
选中的路径显示在对话框里，归等宽：文件路径是数据（[visual-language](visual-language.md)「等宽字体的边界」）；
没选时的「还没有选择文件」是界面文案，用界面字体。

**导出的默认文件名**是 `<连接名>-db<N>-<yyyyMMdd-HHmmss>.csv`（`exportFileName`），集群没有 db，不带那一段。
时间戳让两次导出不会默认撞名；连接名是用户起的标签，什么字符都可能有，Windows 的非法字符换成 `_`，
首尾的点与空格去掉（Windows 会静默吞掉它们），剩下空串用 `redis`。目标已存在时由系统对话框确认覆盖。

导入两种格式二选一：

| 格式 | 任务 | 内容 |
|---|---|---|
| Key 备份（DUMP） | `startImportKeys` | 导出生成的 CSV，每行一个 key，按原值与剩余 TTL `RESTORE` |
| 命令文件 | `startImportCommands` | 纯文本，每行一条命令，逐行走 CLI 那条执行路径；失败的行记一次失败、其余照跑 |

命令文件的说明里写明会改变会话状态的命令（`SELECT`、`MULTI`、`SUBSCRIBE` 等）会被拒：CLI 那一层已经拦下
（[backend/sessions](../backend/sessions.md)「CLI 不能改会话的连接状态」），导入沿用同一条，被拒的行记一次失败；
`MULTI` 到 `EXEC` 的整块都不执行，见 [backend/tasks](../backend/tasks.md)「导入命令文件」。

## 覆盖开关

「覆盖已存在的 Key」只在 Key 备份格式下出现，**默认关**，每次打开对话框都重置为关。
缺省必须是不会丢数据的那一边：导入一份旧备份，默认覆盖就是把线上新写的值静默换回旧的
（[backend/tasks](../backend/tasks.md)「导入 Key」）。命令文件不显示这个开关——文件里写什么就执行什么，没有「覆盖」可选。

| 情况 | 按钮 |
|---|---|
| Key 备份，不覆盖 | `primary`「导入」 |
| Key 备份，覆盖 | **`dangerSolid`**「导入并覆盖已存在的 Key」，页脚红字「已存在的 Key 会被覆盖，不可撤销」 |
| 命令文件 | `primary`「执行命令文件」，页脚提醒命令原样执行 |
| 没选文件 / 只读会话 | 禁用 |

覆盖用危险色，因为被覆盖的原值没有撤销，与删除是同一类破坏（[visual-language](visual-language.md)「Redis 红只用于品牌与危险」）。
后果写在按钮上而不是靠颜色暗示，见 [batch](batch.md)「危险写在按钮上」。命令文件里也可能有删除类命令，
但那是用户自己写的脚本，界面判断不了它危险与否，不上红。

## 结果反馈

- 任务一启动就关对话框，进度在状态栏任务条，任务名按任务类型取自词典（`shell.taskType`）。
- 结束后 toast（`transferToast`）：「已导出 N 个 Key · 已跳过 M 个（已不存在）· 失败 K 个」、
  「已导入 N 个 Key · 已跳过 M 个（已存在，未覆盖）· 失败 K 个」、「已执行 N 条命令 · 失败 K 条」，零项省略；
  有失败用 `danger`，detail 带后端摘要（第一条失败的行号与原因）。
- **已跳过必须说出来。** 后端不单独给字段，前端自己算 `processed - succeeded - failed`
  （[backend/tasks](../backend/tasks.md)「导出与导入：已跳过是第三态」）。导出的数字就是文件里的行数，
  勾 100 个只写了 87 行，不说就是「漏了 13 个」。命令文件没有第三态。
- 停止时用 `warn`：导出说「没有生成文件」（取消不留文件），导入说出停下之前已经导入的个数——那些已经在库里了。
- **导入完成后按全库刷新读数**：`sessions.invalidateKeyspace` 递增 keyspace 版本号，已打开的 key 标签页与
  Key 浏览器重取，这个会话的前缀权威一并作废。改动范围未知，只能当整个 DB 都可能变了。三种结局都刷，
  理由同批量操作（[batch](batch.md)「结果反馈」）；同样只刷读数、不动标签状态。
- 树不跟着版本号刷新，新导入的 key 要「重新扫描」才出现；导入成功的 toast 在 detail 里说一句，免得用户以为没导进去。
- 导出不改数据，不刷新任何东西。

## 只读

- **导出照常可用**：只读拦的是写。所有导出入口在只读会话上都不置灰。
- **导入整个禁用**：`+` 菜单与 DB 行右键的「导入…」置灰，title 写「该连接为只读模式，无法导入」；
  对话框若在只读会话上打开（DB 还没打开时会先开会话再弹框），顶部横幅说明原因，选文件与提交都禁用。
  只读依据只认会话（[backend/sessions](../backend/sessions.md)「只读属于会话」）；后端在任务启动时与每一行写入时还会再拦。

## 入口

| 入口 | 动作 | 预填 |
|---|---|---|
| 标签栏 `+` 菜单 →「导出…」 | 导出 | 模式 `*`（整个 DB），作用域同新标签页 |
| 标签栏 `+` 菜单 →「导入…」 | 导入 | 作用域同新标签页；只读置灰 |
| 树：DB 行右键 →「导出…」 | 导出 | 模式 `*` |
| 树：DB 行右键 →「导入…」 | 导入 | 只读置灰 |
| 树：namespace 右键（含合并行的任意一段）→「导出…」 | 导出 | `matchPatternFor(前缀, 分隔符)`，已转义 |
| 树：key 行右键 →「导出…」 | 导出 | 显式列表 `[该 key]` |
| 树：key 行兼前缀（或右键合并行中间段）→「导出此前缀…」 | 导出 | 同 namespace；文案与上一行的「导出…」区分开 |
| Key 浏览器勾选条 →「导出…」 | 导出 | 勾选的 key（默认显式列表），模式框预填浏览器的筛选模式 |

导入只挂在 `+` 菜单与 DB 行上：它的作用对象是整个 DB，挂在 namespace 或 key 上会让人以为只导入那一片。
DB 行还没打开时，与「新建 Key…」一样先打开会话再弹框。

## 不做

- **导出试算**，理由见「作用范围」。
- **导入试算 / 预览。** 要知道哪些 key 已存在就得逐行 `EXISTS`，等于把导入跑一遍；跳过与失败在 toast 里已经说出来。
- **覆盖默认开，或记住上一次的覆盖选择。** 理由见「覆盖开关」：缺省必须是不丢数据的那一边，上一次的「开」不该替这一次做决定。
- **对话框之外再套一层 `ui.confirm`。** 理由同 [batch](batch.md)「不做」。
- **导入完成后自动重扫树。** 重扫是重操作，树是显式加载的快照，界面上有「重新扫描」；与批量操作同一取舍。
- **导入挂在 namespace / key 右键上。** 理由见「入口」。

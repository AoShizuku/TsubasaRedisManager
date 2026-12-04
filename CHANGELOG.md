# 更新日志

本项目的重要变更记录在此文件。格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循 [语义化版本](https://semver.org/lang/zh-CN/)。0.x 期间次版本号之间可能有不兼容变更。

## [Unreleased]

### 新增

- Stream 可以写了：追加消息、勾选删除、按条数或按 ID 裁剪；删除与裁剪前提示会悬空的消费组待确认消息
- Stream 条目里的单个字段可以选中、解码，并加载被截断的完整值
- 导入 / 导出有界面了：从标签栏 `+` 菜单、Key 树右键或 Key 浏览器的勾选条导出 Key，从 `+` 菜单或 DB 右键导入 Key 备份或命令文件
- 导入 Key 默认不覆盖已存在的 Key；导出与导入结束时会说出跳过了多少个（已不存在 / 已存在）
- 侧栏搜索的结果可以一键带进 Key 浏览器：搜索框尾部的按钮，或「已达上限」提示里的链接，模式不用再手敲一遍
- 在支持字段过期时间的服务端上，Hash 查看器显示每个字段的过期时间并实时倒数，可以单独或勾选批量设置、移除；新增字段时可以直接设过期时间

### 修复

- Redis 5 / 6.0 上 Stream「加载更多」从第二页起失败
- Stream 消费组表的「最后投递 ID」列为空
- 别的客户端改了过期时间或删掉了 key，切回窗口时 Key 标签页的读数会自动更新；倒计时归零后标签页会确认 key 已不存在，树上那一行标灰
- 批量设置过期时间中途失败后，已打开的 Key 标签页读数不刷新
- 搜索结果流入或加载更多后，Key 树的键盘高亮会落到别的 key 上，按 Enter 打开的不是选中的那个
- 在命令行里执行 `SELECT` 或 `RESET` 会让侧栏显示的库与实际读写的库悄悄错开；现在这两条命令会被拒绝，切库请在侧栏展开对应 DB
- 设置过期时间时清空数值框，不再被当成 1 秒提交；现在会提示并禁用「应用」
- 在支持字段过期时间的服务端（Redis 7.4+、Valkey 9、Dragonfly）上，编辑 Hash 字段的值会悄悄清掉这个字段的过期时间，改名也会；现在两者都会保留，改名后的字段沿用原来的到期时刻

## [0.1.0] - 2026-11-22

首个公开版本。项目仍在迭代，尚未稳定。

### 连接与会话

- 单机、集群、Sentinel；TLS（含客户端证书）与 SSH 隧道
- 连接密码、SSH 口令与私钥口令存系统凭据管理器
- 从 ARDM 的连接配置导入
- 只读按会话生效，写路径在后端入口拦截；会话按 DB 划分
- 按服务端能力（版本、参数、模块）启用功能，不可用时给出原因；兼容 Valkey、KeyDB、Dragonfly

### Key 浏览

- 虚拟化 Key 树：命名空间折叠、紧凑路径、缩进引导线、TTL 标记
- 按前缀扫描与搜索，计数随扫描逐步收敛
- Key 浏览器：可排序的虚拟化表格、多选与内存分析

### 查看与编辑

- String、Hash、List、Set、ZSet、Stream（只读）、HyperLogLog 分类型查看器，各按自己的分页语义取值
- 大值由后端截断，截断后编辑器只读
- 新建与克隆 Key（含跨连接），TTL 查看与修改
- 解码链：gzip、Deflate、Brotli、MessagePack、Protobuf、PHP serialize；pickle 与 Java 序列化只读解析

### 批量与工具

- 批量删除、批量 TTL，均支持试算
- 导入导出、内存分析，进度可取消
- CLI、MONITOR、Pub/Sub

[Unreleased]: https://github.com/AoShizuku/TsubasaRedisManager/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/AoShizuku/TsubasaRedisManager/releases/tag/v0.1.0

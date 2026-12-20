# 凭据存储

覆盖：`src-tauri/src/services/credential_store.rs`、`src-tauri/src/services/connection_store.rs`、`src-tauri/src/commands/connection_store.rs`、`src-tauri/src/commands/redis.rs`（`redis_open_stored_connection`）、`src-tauri/src/error_codes.rs`（`ConnectionStore*`）、`src/types/ipc.ts`（`SecretField`、`connection_store.*`）

连接的四个秘密字段（`credential_store::SecretField`：Redis 密码、SSH 密码、SSH 私钥口令、哨兵节点密码）只存在系统密钥链，不进 `connections.json`。配置文件只保存结构化配置与「是否存了密码」的布尔标志，让不涉及密码读写的操作完全脱离系统密钥链。

## `savedSecrets` 标志与字段名

`StoredConnectionConfig` 上有一个可缺省的 `savedSecrets`（`SavedSecrets`，四个布尔值，camelCase 对应四个 `SecretField`）：

- **「是否存了密码」不是秘密**：`ConnectionSummary` 与 `ConnectionEditDraft` 的 `has*` 标志本就要给前端展示，记在配置文件里不增加敏感信息暴露。
- **`Some(flags)` 是权威标志，`None` 表示旧条目尚未回填**：序列化时 `None` 省略字段，反序列化缺省即为 `None`，不另设配置文件版本号。
- **两套字段名各自固定**：
  - `SecretField::as_str`（`redis_auth`、`ssh_password`、`ssh_passphrase`、`sentinel_node_password`）用于拼系统密钥链里的条目账号名（`{connection_key}:{field}`），**不能改动**，否则升级后已有用户的凭据全部读不出来；
  - `SecretField::ipc_name` 与 `SecretField` 的 serde 序列化（`redisAuth`、`sshPassword`、`sshPassphrase`、`sentinelNodePassword`）用于跨 IPC 与错误参数（`src/types/ipc.ts` 的 `SecretField`）。

## 列表、编辑与排序：零密钥链调用与旧配置回填

`list_connections`、`get_connection` 与 `reorder_connections` 按 `resolve_or_backfill_flags` 取标志：

- **已有 `savedSecrets` 的条目直接读标志，不碰密钥链**：即使系统密钥链完全不可用，连接列表、编辑对话框与拖拽排序也能正常完成；在 macOS 上不会在启动时为每个连接逐条触发钥匙串授权弹窗。
- **缺省 `savedSecrets` 的旧条目按适用范围探测一次**：始终查 `RedisAuth`；启用了 `sshOptions` 时再查 `SshPassword` 与 `SshPassphrase`；启用了 `sentinelOptions` 时再查 `SentinelNodePassword`。
  - 全部探测成功：补上 `saved_secrets = Some(flags)`。`list_connections` 处理完所有条目后统一写回一次；`get_connection` 与 `list_connections` 的回填写盘是尽力而为（不因磁盘临时不可写阻断打开），`reorder_connections` 随排序在同一次 `write_store` 里一并落盘。
  - 任一探测失败：该条目按全 `false` 展示，**保持 `saved_secrets = None`** 留待下次重试，不让整份列表或编辑对话框失败。
- **回填写盘不会与保存竞争**：`commands/connection_store.rs` 里的全部 `connection_store_*` 都是同步 Tauri 命令，在主线程上逐个执行，不会出现并发读写 `connections.json`。

## 打开连接：`secret_missing` 与绝不回写

`resolve_connection_config` 只读不写，按适用字段走 `resolve_secret_field`：

- **有 `savedSecrets`**：
  - 标志为 `false` 的字段直接返回 `None`，不碰密钥链；
  - 标志为 `true` 的字段查密钥链：读到值正常返回；密钥链返回 `None`（例如用户在系统钥匙串里手动删掉了条目）时，报 `ErrorCode::ConnectionStoreSecretMissing`（`connection_store.secret_missing`，`args.field` 为 `field.ipc_name()`），不把它当作「没设密码」继续连——否则用户只能看到下游的 `NOAUTH` 或 SSH 认证失败，真正原因被遮住了。
- **缺省 `savedSecrets` 的旧条目**：照旧查询适用字段，返回 `None` 视为未设置密码，不报 `secret_missing`。
- **绝不在打开连接时写 `connections.json`**：`redis_open_stored_connection` 是异步命令，不在主线程上执行，写文件会与同步的 `connection_store_*` 竞争。用户重新编辑并保存连接时，标志自然更正。

## 保存、迁移与删除

### 保存（`save_connection`）

1. **三态判定**：把四个字段各自归为 `Set(新值)` / `Clear` / `Keep`（`clear_*` 为 `true`，或整段 `sshOptions` / `sentinelOptions` 被去掉，都算 `Clear`；非空白字符串算 `Set`；其余算 `Keep`）。
2. **先算新标志再校验**：对新建连接与已有 `savedSecrets` 的连接，不碰密钥链就能算出 `new_flags`，并据此做 `validate_draft`（SSH「密码或私钥至少一项」按 `new_flags.ssh_password` 判）。校验不过直接失败，零密钥链调用。
3. **按需读回滚值**：
   - `Keep` 绝不碰密钥链；
   - 原标志为 `false` 时的 `Clear` 绝不碰密钥链；
   - 原标志为 `false` 时的 `Set` 不先读密钥链（回滚值是 `None`，失败时删除该条目即可）；
   - 只有原标志为 `true` 且操作是 `Set` 或 `Clear` 时才先读当前值：新旧值相同则跳过 `set_secret`，条目本就不存在则跳过 `delete_secret`；
   - 缺省 `savedSecrets` 的旧条目保存前，先探测适用字段一次，同时补齐 `Keep` 的真实标志并拿到回滚值。
4. **先写配置再改密钥链，失败回滚**：先写入带 `saved_secrets: Some(new_flags)` 的配置，再依次应用真正有变化的密钥链操作；任一步失败，只恢复**在出错前已实际改动过的字段**（有旧值则 `set_secret`，无旧值则 `delete_secret`），并回滚 `connections.json`。
5. **直接构造摘要**：返回的 `ConnectionSummary` 直接由 `new_flags` 生成，不再回读密钥链。

旧格式导入（`migrate_legacy_connections`）经 `save_connection` 写入，自动带上 `savedSecrets`。

### 删除（`delete_connection`）

- 有 `savedSecrets` 时，只删标志为 `true` 的字段；全为 `false` 时零密钥链调用。
- 缺省 `savedSecrets` 或连接不在配置文件里时，照旧清理全部四个字段。
- 始终先删密钥链、成功后再从 `connections.json` 移除并落盘，删密钥链失败时保留配置以便重试。

## 平台 store 与可重试初始化

`credential_store.rs` 直接依赖 `keyring-core` 与三个平台 store crate，不走 `keyring` 便捷层的全局默认 store：

- **三平台 store 与 feature**：
  - Windows：`windows-native-keyring-store`（默认配置）；
  - macOS：`apple-native-keyring-store`（`keychain` feature）；
  - Linux 及其他桌面 Unix：`zbus-secret-service-keyring-store`（`crypto-rust` feature）。
- **凭据名与升级兼容**：各平台一律使用 `Store::new()` 默认配置，条目经 `store.build(KEYRING_SERVICE_NAME, &account_name(connection_key, field), None)` 构造，不改变 service 名与 `{connection_key}:{field}` 账号名拼法。Windows 下的目标名固定为 `{connection_key}:{field}.com.tsubasa.redismanager.connection`，由 `cfg(windows)` 单测 `windows_target_name_matches_keyring_v1` 通过显式 `target` 修饰符读回并验证。
- **可重试缓存（`StoreCache`）**：`PLATFORM_STORE` 持有 `Mutex<Option<Arc<keyring_core::CredentialStore>>>`，不调用 `keyring_core::set_default_store`（后者一旦构造失败就粘住不可恢复）。构造失败时不写入缓存，下次调用重新构造；运行时遇到 `NoStorageAccess`、`PlatformFailure` 或 `NoDefaultStore` 时按 `Arc::ptr_eq` 丢弃失效的缓存实例，使密钥服务事后启动、解锁或重启后不必重启应用即可恢复。
- **错误归类**：store 构造失败，以及上述三类运行时存储不可达错误，统一归为 `ErrorCode::ConnectionStoreSecretUnavailable`；`NoEntry` 在读时返回 `Ok(None)`、删时返回 `Ok(())`；其余错误保留缓存并按操作归为 `ConnectionStoreSecretReadFailed` / `WriteFailed` / `DeleteFailed`。`KeyringCredentialStore` 仍为零大小类型，调用方不感知缓存细节。

## 不做

- **密钥链不可用时退回明文写进 `connections.json`。** 配置文件只存「是否存了密码」四个布尔标志，绝不落盘密码明文。
- **给 `connections.json` 另设格式版本号。** `savedSecrets` 缺省本身就表达「尚未回填的旧条目」，允许单条失败后继续保留缺省并在下次补全，不需要整份文件一次性升级。
- **在 `resolve_connection_config` 里顺手回填或修正 `savedSecrets`。** `redis_open_stored_connection` 是异步命令，在非主线程上写配置文件会与同步的 `connection_store_*` 命令产生竞态。
- **改 `SecretField::as_str` 对齐前端的 camelCase。** 它参与拼装 OS 密钥链的账号名，改动会破坏存量凭据的读取；IPC 与错误参数走单独的 `SecretField::ipc_name`。

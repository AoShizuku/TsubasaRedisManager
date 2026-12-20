use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use keyring_core::Error as KeyringError;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult, ErrorCode};

const KEYRING_SERVICE_NAME: &str = "com.tsubasa.redismanager.connection";

#[cfg(windows)]
pub const KEYCHAIN_BACKEND: &str = "windows";
#[cfg(target_os = "macos")]
pub const KEYCHAIN_BACKEND: &str = "macos";
#[cfg(not(any(windows, target_os = "macos")))]
pub const KEYCHAIN_BACKEND: &str = "secret-service";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretField {
    RedisAuth,
    SshPassword,
    SshPassphrase,
    SentinelNodePassword,
}

impl SecretField {
    pub fn as_str(self) -> &'static str {
        match self {
            SecretField::RedisAuth => "redis_auth",
            SecretField::SshPassword => "ssh_password",
            SecretField::SshPassphrase => "ssh_passphrase",
            SecretField::SentinelNodePassword => "sentinel_node_password",
        }
    }

    /// 跨 IPC 与错误参数用的字段名，与 `#[serde(rename_all = "camelCase")]` 一致。
    pub const fn ipc_name(self) -> &'static str {
        match self {
            SecretField::RedisAuth => "redisAuth",
            SecretField::SshPassword => "sshPassword",
            SecretField::SshPassphrase => "sshPassphrase",
            SecretField::SentinelNodePassword => "sentinelNodePassword",
        }
    }

    pub const fn all() -> [SecretField; 4] {
        [
            SecretField::RedisAuth,
            SecretField::SshPassword,
            SecretField::SshPassphrase,
            SecretField::SentinelNodePassword,
        ]
    }
}

pub trait CredentialStore: Send + Sync {
    fn get_secret(&self, connection_key: &str, field: SecretField) -> AppResult<Option<String>>;
    fn set_secret(&self, connection_key: &str, field: SecretField, value: &str) -> AppResult<()>;
    fn delete_secret(&self, connection_key: &str, field: SecretField) -> AppResult<()>;

    fn delete_all_connection_secrets(&self, connection_key: &str) -> AppResult<()> {
        for field in SecretField::all() {
            self.delete_secret(connection_key, field)?;
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct MemoryCredentialStore {
    secrets: Arc<Mutex<HashMap<(String, SecretField), String>>>,
}

impl CredentialStore for MemoryCredentialStore {
    fn get_secret(&self, connection_key: &str, field: SecretField) -> AppResult<Option<String>> {
        Ok(self
            .secrets
            .lock()
            .map_err(|e| {
                connection_store_error(ErrorCode::ConnectionStoreSecretReadFailed, e.to_string())
            })?
            .get(&(connection_key.to_string(), field))
            .cloned())
    }

    fn set_secret(&self, connection_key: &str, field: SecretField, value: &str) -> AppResult<()> {
        self.secrets
            .lock()
            .map_err(|e| {
                connection_store_error(ErrorCode::ConnectionStoreSecretWriteFailed, e.to_string())
            })?
            .insert((connection_key.to_string(), field), value.to_string());

        Ok(())
    }

    fn delete_secret(&self, connection_key: &str, field: SecretField) -> AppResult<()> {
        self.secrets
            .lock()
            .map_err(|e| {
                connection_store_error(ErrorCode::ConnectionStoreSecretDeleteFailed, e.to_string())
            })?
            .remove(&(connection_key.to_string(), field));

        Ok(())
    }
}

type CoreStore = Arc<keyring_core::CredentialStore>;
type StoreFactory = fn() -> keyring_core::Result<CoreStore>;

/// 自己持有的平台 store 缓存（不走 `keyring_core::set_default_store`）：
/// 构造失败时不缓存，下次调用重试；运行时遇到存储不可达也丢掉缓存，方便密钥服务重启后恢复。
struct StoreCache<F> {
    slot: Mutex<Option<CoreStore>>,
    init: F,
}

impl<F> StoreCache<F>
where
    F: Fn() -> keyring_core::Result<CoreStore> + Send + Sync,
{
    fn new(init: F) -> Self {
        Self {
            slot: Mutex::new(None),
            init,
        }
    }

    fn get_or_init(&self) -> keyring_core::Result<CoreStore> {
        let mut guard = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(store) = guard.as_ref() {
            return Ok(Arc::clone(store));
        }

        let store = (self.init)()?;
        *guard = Some(Arc::clone(&store));
        Ok(store)
    }

    fn invalidate(&self, failed: &CoreStore) {
        let mut guard = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, failed))
        {
            *guard = None;
        }
    }

    fn get_store(&self) -> AppResult<CoreStore> {
        self.get_or_init()
            .map_err(|e| secret_unavailable_error(e.to_string()))
    }

    fn map_op_error(&self, store: &CoreStore, err: KeyringError, fallback: ErrorCode) -> AppError {
        if is_unavailable_error(&err) {
            self.invalidate(store);
            return secret_unavailable_error(err.to_string());
        }

        connection_store_error(fallback, err.to_string())
    }
}

impl<F> CredentialStore for StoreCache<F>
where
    F: Fn() -> keyring_core::Result<CoreStore> + Send + Sync,
{
    fn get_secret(&self, connection_key: &str, field: SecretField) -> AppResult<Option<String>> {
        let store = self.get_store()?;
        let result = store
            .build(
                KEYRING_SERVICE_NAME,
                &account_name(connection_key, field),
                None,
            )
            .and_then(|entry| entry.get_password());
        match result {
            Ok(secret) => Ok(Some(secret)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(e) => Err(self.map_op_error(&store, e, ErrorCode::ConnectionStoreSecretReadFailed)),
        }
    }

    fn set_secret(&self, connection_key: &str, field: SecretField, value: &str) -> AppResult<()> {
        let store = self.get_store()?;
        store
            .build(
                KEYRING_SERVICE_NAME,
                &account_name(connection_key, field),
                None,
            )
            .and_then(|entry| entry.set_password(value))
            .map_err(|e| self.map_op_error(&store, e, ErrorCode::ConnectionStoreSecretWriteFailed))
    }

    fn delete_secret(&self, connection_key: &str, field: SecretField) -> AppResult<()> {
        let store = self.get_store()?;
        let result = store
            .build(
                KEYRING_SERVICE_NAME,
                &account_name(connection_key, field),
                None,
            )
            .and_then(|entry| entry.delete_credential());
        match result {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(e) => {
                Err(self.map_op_error(&store, e, ErrorCode::ConnectionStoreSecretDeleteFailed))
            }
        }
    }
}

fn is_unavailable_error(err: &KeyringError) -> bool {
    matches!(
        err,
        KeyringError::NoStorageAccess(_)
            | KeyringError::PlatformFailure(_)
            | KeyringError::NoDefaultStore
    )
}

#[cfg(windows)]
fn create_platform_store() -> keyring_core::Result<CoreStore> {
    let store: CoreStore = windows_native_keyring_store::Store::new()?;
    Ok(store)
}

#[cfg(target_os = "macos")]
fn create_platform_store() -> keyring_core::Result<CoreStore> {
    let store: CoreStore = apple_native_keyring_store::keychain::Store::new()?;
    Ok(store)
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn create_platform_store() -> keyring_core::Result<CoreStore> {
    let store: CoreStore = zbus_secret_service_keyring_store::Store::new()?;
    Ok(store)
}

#[cfg(not(any(windows, all(unix, not(any(target_os = "ios", target_os = "android"))))))]
fn create_platform_store() -> keyring_core::Result<CoreStore> {
    Err(KeyringError::NotSupportedByStore(
        "No platform credential store is configured for this target".to_string(),
    ))
}

static PLATFORM_STORE: LazyLock<StoreCache<StoreFactory>> =
    LazyLock::new(|| StoreCache::new(create_platform_store));

#[derive(Debug, Clone, Default)]
pub struct KeyringCredentialStore;

impl CredentialStore for KeyringCredentialStore {
    fn get_secret(&self, connection_key: &str, field: SecretField) -> AppResult<Option<String>> {
        PLATFORM_STORE.get_secret(connection_key, field)
    }

    fn set_secret(&self, connection_key: &str, field: SecretField, value: &str) -> AppResult<()> {
        PLATFORM_STORE.set_secret(connection_key, field, value)
    }

    fn delete_secret(&self, connection_key: &str, field: SecretField) -> AppResult<()> {
        PLATFORM_STORE.delete_secret(connection_key, field)
    }
}

/// 连接配置存储的失败（`connection_store.*`）。detail 是文件系统或系统凭据库的原文。
pub fn connection_store_error(code: ErrorCode, detail: String) -> AppError {
    AppError::coded(code).detail(detail).into()
}

/// 系统密钥链不可用（`connection_store.secret_unavailable`），带上平台实现标识供前端出文案。
pub fn secret_unavailable_error(detail: String) -> AppError {
    AppError::coded(ErrorCode::ConnectionStoreSecretUnavailable)
        .arg("backend", KEYCHAIN_BACKEND)
        .detail(detail)
        .into()
}

fn account_name(connection_key: &str, field: SecretField) -> String {
    format!("{}:{}", connection_key, field.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_sets_gets_and_deletes_each_secret_field() {
        let store = MemoryCredentialStore::default();

        store
            .set_secret("conn-1", SecretField::RedisAuth, "redis-secret")
            .unwrap();
        store
            .set_secret("conn-1", SecretField::SshPassword, "ssh-secret")
            .unwrap();
        store
            .set_secret("conn-1", SecretField::SshPassphrase, "phrase-secret")
            .unwrap();
        store
            .set_secret(
                "conn-1",
                SecretField::SentinelNodePassword,
                "sentinel-secret",
            )
            .unwrap();

        assert_eq!(
            store
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("redis-secret")
        );
        assert_eq!(
            store
                .get_secret("conn-1", SecretField::SshPassword)
                .unwrap()
                .as_deref(),
            Some("ssh-secret")
        );
        assert_eq!(
            store
                .get_secret("conn-1", SecretField::SshPassphrase)
                .unwrap()
                .as_deref(),
            Some("phrase-secret")
        );
        assert_eq!(
            store
                .get_secret("conn-1", SecretField::SentinelNodePassword)
                .unwrap()
                .as_deref(),
            Some("sentinel-secret")
        );

        store
            .delete_secret("conn-1", SecretField::RedisAuth)
            .unwrap();

        assert_eq!(
            store.get_secret("conn-1", SecretField::RedisAuth).unwrap(),
            None
        );
        assert_eq!(
            store
                .get_secret("conn-1", SecretField::SshPassword)
                .unwrap()
                .as_deref(),
            Some("ssh-secret")
        );
    }

    #[test]
    fn memory_store_deletes_all_connection_secrets() {
        let store = MemoryCredentialStore::default();

        store
            .set_secret("conn-1", SecretField::RedisAuth, "redis-secret")
            .unwrap();
        store
            .set_secret("conn-1", SecretField::SshPassword, "ssh-secret")
            .unwrap();
        store
            .set_secret("conn-2", SecretField::RedisAuth, "other")
            .unwrap();

        store.delete_all_connection_secrets("conn-1").unwrap();

        assert_eq!(
            store.get_secret("conn-1", SecretField::RedisAuth).unwrap(),
            None
        );
        assert_eq!(
            store
                .get_secret("conn-1", SecretField::SshPassword)
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .get_secret("conn-2", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("other")
        );
    }

    struct FailingCred {
        make_error: fn() -> KeyringError,
    }

    impl keyring_core::api::CredentialApi for FailingCred {
        fn set_secret(&self, _secret: &[u8]) -> keyring_core::Result<()> {
            Err((self.make_error)())
        }

        fn get_secret(&self) -> keyring_core::Result<Vec<u8>> {
            Err((self.make_error)())
        }

        fn delete_credential(&self) -> keyring_core::Result<()> {
            Err((self.make_error)())
        }

        fn get_credential(&self) -> keyring_core::Result<Option<Arc<keyring_core::Credential>>> {
            Err((self.make_error)())
        }

        fn get_specifiers(&self) -> Option<(String, String)> {
            None
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    struct FailingStore {
        make_error: fn() -> KeyringError,
    }

    fn failing_store(make_error: fn() -> KeyringError) -> CoreStore {
        Arc::new(FailingStore { make_error })
    }

    impl keyring_core::api::CredentialStoreApi for FailingStore {
        fn vendor(&self) -> String {
            "test-failing-store".to_string()
        }

        fn id(&self) -> String {
            "test-failing-store".to_string()
        }

        fn build(
            &self,
            _service: &str,
            _user: &str,
            _modifiers: Option<&HashMap<&str, &str>>,
        ) -> keyring_core::Result<keyring_core::Entry> {
            Ok(keyring_core::Entry::new_with_credential(Arc::new(
                FailingCred {
                    make_error: self.make_error,
                },
            )))
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn store_cache_retries_after_init_failure_and_reuses_store_after_success() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_init = Arc::clone(&calls);
        let cache = StoreCache::new(move || {
            let attempt = calls_for_init.fetch_add(1, Ordering::SeqCst) + 1;
            if attempt == 1 {
                return Err(KeyringError::NoStorageAccess(Box::new(
                    std::io::Error::other("secret service not started yet"),
                )));
            }
            let store: CoreStore = keyring_core::mock::Store::new()?;
            Ok(store)
        });

        let err = cache
            .get_secret("conn-1", SecretField::RedisAuth)
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::ConnectionStoreSecretUnavailable);
        assert_eq!(
            err.payload().args.get("backend"),
            Some(&crate::error::ErrorArg::from(KEYCHAIN_BACKEND))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        cache
            .set_secret("conn-1", SecretField::RedisAuth, "secret-1")
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        assert_eq!(
            cache
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("secret-1")
        );
        cache
            .delete_secret("conn-1", SecretField::RedisAuth)
            .unwrap();
        assert_eq!(
            cache.get_secret("conn-1", SecretField::RedisAuth).unwrap(),
            None
        );
        // 后续调用复用已缓存的 store，不再重复构造。
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn store_cache_evicts_and_rebuilds_on_runtime_unavailable_errors() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        fn make_no_storage_access() -> KeyringError {
            KeyringError::NoStorageAccess(Box::new(std::io::Error::other("keyring locked")))
        }

        fn make_platform_failure() -> KeyringError {
            KeyringError::PlatformFailure(Box::new(std::io::Error::other("dbus disconnected")))
        }

        for make_error in [
            make_no_storage_access as fn() -> KeyringError,
            make_platform_failure,
        ] {
            let calls = Arc::new(AtomicUsize::new(0));
            let calls_for_init = Arc::clone(&calls);
            let cache = StoreCache::new(move || {
                let attempt = calls_for_init.fetch_add(1, Ordering::SeqCst) + 1;
                if attempt == 1 {
                    return Ok(failing_store(make_error));
                }
                let store: CoreStore = keyring_core::mock::Store::new()?;
                Ok(store)
            });

            let err = cache
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap_err();
            assert_eq!(err.code(), ErrorCode::ConnectionStoreSecretUnavailable);
            assert_eq!(
                err.payload().args.get("backend"),
                Some(&crate::error::ErrorArg::from(KEYCHAIN_BACKEND))
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1);

            cache
                .set_secret("conn-1", SecretField::RedisAuth, "recovered")
                .unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert_eq!(
                cache
                    .get_secret("conn-1", SecretField::RedisAuth)
                    .unwrap()
                    .as_deref(),
                Some("recovered")
            );
            assert_eq!(calls.load(Ordering::SeqCst), 2);
        }

        // 写与删路径上的运行时不可达同样会作废缓存并触发重建。
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_init = Arc::clone(&calls);
        let cache = StoreCache::new(move || {
            let attempt = calls_for_init.fetch_add(1, Ordering::SeqCst) + 1;
            match attempt {
                1 => Ok(failing_store(make_no_storage_access)),
                2 => Ok(failing_store(make_platform_failure)),
                _ => {
                    let store: CoreStore = keyring_core::mock::Store::new()?;
                    Ok(store)
                }
            }
        });

        let set_err = cache
            .set_secret("conn-1", SecretField::RedisAuth, "v1")
            .unwrap_err();
        assert_eq!(set_err.code(), ErrorCode::ConnectionStoreSecretUnavailable);
        assert_eq!(
            set_err.payload().args.get("backend"),
            Some(&crate::error::ErrorArg::from(KEYCHAIN_BACKEND))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let delete_err = cache
            .delete_secret("conn-1", SecretField::RedisAuth)
            .unwrap_err();
        assert_eq!(
            delete_err.code(),
            ErrorCode::ConnectionStoreSecretUnavailable
        );
        assert_eq!(
            delete_err.payload().args.get("backend"),
            Some(&crate::error::ErrorArg::from(KEYCHAIN_BACKEND))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        cache
            .set_secret("conn-1", SecretField::RedisAuth, "v2")
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        // 用旧 store 引用调用 invalidate 不会误伤已经重建好的新 store。
        let stale = failing_store(make_platform_failure);
        cache.invalidate(&stale);
        assert_eq!(
            cache
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("v2")
        );
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn store_cache_keeps_cached_store_on_non_unavailable_errors() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        fn make_too_long() -> KeyringError {
            KeyringError::TooLong("secret".to_string(), 10)
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_init = Arc::clone(&calls);
        let cache = StoreCache::new(move || {
            calls_for_init.fetch_add(1, Ordering::SeqCst);
            Ok(failing_store(make_too_long))
        });

        let read_err = cache
            .get_secret("conn-1", SecretField::RedisAuth)
            .unwrap_err();
        assert_eq!(read_err.code(), ErrorCode::ConnectionStoreSecretReadFailed);

        let write_err = cache
            .set_secret("conn-1", SecretField::RedisAuth, "too-long-secret")
            .unwrap_err();
        assert_eq!(
            write_err.code(),
            ErrorCode::ConnectionStoreSecretWriteFailed
        );

        let delete_err = cache
            .delete_secret("conn-1", SecretField::RedisAuth)
            .unwrap_err();
        assert_eq!(
            delete_err.code(),
            ErrorCode::ConnectionStoreSecretDeleteFailed
        );

        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(windows)]
    #[test]
    fn windows_target_name_matches_keyring_v1() {
        use keyring_core::api::CredentialStoreApi;

        let key = format!("tsubasa-test-{}", uuid::Uuid::new_v4());
        let expected_target = format!("{key}:redis_auth.com.tsubasa.redismanager.connection");

        struct CleanupGuard {
            key: String,
            target: String,
        }

        impl Drop for CleanupGuard {
            fn drop(&mut self) {
                if let Ok(store) = windows_native_keyring_store::Store::new() {
                    let mods = HashMap::from([("target", self.target.as_str())]);
                    if let Ok(entry) = store.build("", "", Some(&mods)) {
                        let _ = entry.delete_credential();
                    }
                }
                let _ = KeyringCredentialStore.delete_secret(&self.key, SecretField::RedisAuth);
            }
        }

        let _guard = CleanupGuard {
            key: key.clone(),
            target: expected_target.clone(),
        };

        KeyringCredentialStore
            .set_secret(&key, SecretField::RedisAuth, "compat-secret-value")
            .unwrap();

        let raw_store = windows_native_keyring_store::Store::new().unwrap();
        let mods = HashMap::from([("target", expected_target.as_str())]);
        let raw_entry = raw_store.build("", "", Some(&mods)).unwrap();

        assert_eq!(raw_entry.get_password().unwrap(), "compat-secret-value");

        raw_entry.delete_credential().unwrap();
        assert_eq!(
            KeyringCredentialStore
                .get_secret(&key, SecretField::RedisAuth)
                .unwrap(),
            None
        );
    }
}

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AppError, AppResult, ErrorCode};
use crate::models::{
    ConnectionConfig, ConnectionEditDraft, ConnectionMigrationResult, ConnectionSaveDraft,
    ConnectionSaveResult, ConnectionStoreSentinelDraft, ConnectionStoreSshDraft, ConnectionSummary,
    SentinelOptions, SshOptions, SslOptions, TransientSecrets,
};
use crate::services::credential_store::{connection_store_error, CredentialStore, SecretField};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredConnections {
    #[serde(default)]
    connections: BTreeMap<String, StoredConnectionConfig>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedSecrets {
    #[serde(default)]
    redis_auth: bool,
    #[serde(default)]
    ssh_password: bool,
    #[serde(default)]
    ssh_passphrase: bool,
    #[serde(default)]
    sentinel_node_password: bool,
}

impl SavedSecrets {
    fn get(&self, field: SecretField) -> bool {
        match field {
            SecretField::RedisAuth => self.redis_auth,
            SecretField::SshPassword => self.ssh_password,
            SecretField::SshPassphrase => self.ssh_passphrase,
            SecretField::SentinelNodePassword => self.sentinel_node_password,
        }
    }

    fn set(&mut self, field: SecretField, value: bool) {
        match field {
            SecretField::RedisAuth => self.redis_auth = value,
            SecretField::SshPassword => self.ssh_password = value,
            SecretField::SshPassphrase => self.ssh_passphrase = value,
            SecretField::SentinelNodePassword => self.sentinel_node_password = value,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredConnectionConfig {
    name: Option<String>,
    host: String,
    port: u16,
    username: Option<String>,
    db: Option<i64>,
    separator: Option<String>,
    connection_read_only: Option<bool>,
    cluster: Option<bool>,
    color: Option<String>,
    order: Option<i64>,
    ssl_options: Option<SslOptions>,
    ssh_options: Option<StoredSshOptions>,
    sentinel_options: Option<StoredSentinelOptions>,
    /// `None` 表示旧版本写入、尚未回填；`Some` 是权威的「密钥链里是否存了密码」标志。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved_secrets: Option<SavedSecrets>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSshOptions {
    host: String,
    port: u16,
    username: String,
    privatekey: Option<String>,
    privatekeybookmark: Option<String>,
    timeout: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSentinelOptions {
    master_name: String,
}

pub fn list_connections(
    path: impl AsRef<Path>,
    secrets: &dyn CredentialStore,
) -> AppResult<Vec<ConnectionSummary>> {
    let path = path.as_ref();
    let mut store = read_store(path)?;
    let (summaries, dirty) = collect_summaries(&mut store, secrets);
    if dirty {
        // 同步命令在主线程串行执行，不会与保存竞争；回填落盘尽力而为，不因写盘失败阻断列表加载。
        let _ = write_store(path, &store);
    }
    Ok(summaries)
}

pub fn get_connection(
    path: impl AsRef<Path>,
    secrets: &dyn CredentialStore,
    key: &str,
) -> AppResult<ConnectionEditDraft> {
    let path = path.as_ref();
    let mut store = read_store(path)?;
    let (draft, dirty) = {
        let config = store.connections.get_mut(key).ok_or_else(|| {
            connection_store_error(
                ErrorCode::ConnectionStoreNotFound,
                format!("connection key: {key}"),
            )
        })?;
        let (flags, backfilled) = resolve_or_backfill_flags(secrets, key, config);
        let draft = ConnectionEditDraft {
            key: Some(key.to_string()),
            name: config.name.clone(),
            host: config.host.clone(),
            port: config.port,
            username: config.username.clone(),
            db: config.db,
            separator: config.separator.clone(),
            connection_read_only: config.connection_read_only,
            cluster: config.cluster,
            color: config.color.clone(),
            order: config.order,
            auth: None,
            ssl_options: config.ssl_options.clone(),
            ssh_options: config.ssh_options.as_ref().map(redacted_ssh_draft),
            sentinel_options: config
                .sentinel_options
                .as_ref()
                .map(redacted_sentinel_draft),
            has_auth: flags.redis_auth,
            has_ssh_password: config.ssh_options.is_some() && flags.ssh_password,
            has_ssh_passphrase: config.ssh_options.is_some() && flags.ssh_passphrase,
            has_sentinel_node_password: config.sentinel_options.is_some()
                && flags.sentinel_node_password,
        };
        (draft, backfilled)
    };
    if dirty {
        let _ = write_store(path, &store);
    }
    Ok(draft)
}

pub fn save_connection(
    path: impl AsRef<Path>,
    secrets: &dyn CredentialStore,
    draft: ConnectionSaveDraft,
) -> AppResult<ConnectionSaveResult> {
    save_connection_inner(path, secrets, draft, true)
}

fn save_connection_inner(
    path: impl AsRef<Path>,
    secrets: &dyn CredentialStore,
    draft: ConnectionSaveDraft,
    allow_degrade: bool,
) -> AppResult<ConnectionSaveResult> {
    let path = path.as_ref();
    let mut store = read_store(path)?;
    let key = draft
        .key
        .clone()
        .filter(|key| !key.trim().is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let previous_config = store.connections.get(&key).cloned();
    let plan = prepare_save_plan(
        secrets,
        &key,
        &draft,
        previous_config.as_ref(),
        allow_degrade,
    )?;

    let stored = stored_from_draft(&draft, plan.stored_flags);
    store.connections.insert(key.clone(), stored);
    write_store(path, &store)?;

    let outcome = match apply_secret_mutations(secrets, &key, &plan.mutations, allow_degrade) {
        Ok(outcome) => outcome,
        Err(err) => {
            rollback_config(path, &mut store, &key, previous_config);
            return Err(err);
        }
    };

    let mut actual_flags = plan.actual_flags;
    let mut unsaved_set = [false; 4];
    for field in plan.unsaved_secrets {
        unsaved_set[secret_field_index(field)] = true;
    }
    for field in outcome.degraded_clear {
        actual_flags.set(field, false);
    }
    for field in outcome.degraded_set {
        actual_flags.set(field, false);
        unsaved_set[secret_field_index(field)] = true;
    }

    let final_stored_flags = plan.stored_flags.map(|_| actual_flags);
    if final_stored_flags != plan.stored_flags {
        if let Some(config) = store.connections.get_mut(&key) {
            config.saved_secrets = final_stored_flags;
        }
        if let Err(err) = write_store(path, &store) {
            rollback_applied_mutations(secrets, &key, &plan.mutations, &outcome.applied_indices);
            rollback_config(path, &mut store, &key, previous_config);
            return Err(err);
        }
    }

    let unsaved_secrets = SecretField::all()
        .into_iter()
        .filter(|field| unsaved_set[secret_field_index(*field)])
        .collect();

    let config = store
        .connections
        .get(&key)
        .expect("saved connection should exist");
    Ok(ConnectionSaveResult {
        summary: summary_for(&key, config, actual_flags),
        unsaved_secrets,
    })
}

pub fn delete_connection(
    path: impl AsRef<Path>,
    secrets: &dyn CredentialStore,
    key: &str,
) -> AppResult<()> {
    let path = path.as_ref();
    let mut store = read_store(path)?;
    match store.connections.get(key) {
        Some(config) => match config.saved_secrets {
            Some(flags) => {
                for field in SecretField::all() {
                    if flags.get(field) {
                        secrets.delete_secret(key, field)?;
                    }
                }
            }
            None => secrets.delete_all_connection_secrets(key)?,
        },
        None => secrets.delete_all_connection_secrets(key)?,
    }
    store.connections.remove(key);
    write_store(path, &store)
}

pub fn reorder_connections(
    path: impl AsRef<Path>,
    secrets: &dyn CredentialStore,
    keys: Vec<String>,
) -> AppResult<Vec<ConnectionSummary>> {
    let path = path.as_ref();
    let mut store = read_store(path)?;
    for (index, key) in keys.iter().enumerate() {
        if let Some(config) = store.connections.get_mut(key) {
            config.order = Some(index as i64);
        }
    }
    let (summaries, _dirty) = collect_summaries(&mut store, secrets);
    write_store(path, &store)?;
    Ok(summaries)
}

pub fn resolve_connection_config(
    path: impl AsRef<Path>,
    secrets: &dyn CredentialStore,
    key: &str,
    db: Option<i64>,
    transient: Option<&TransientSecrets>,
) -> AppResult<ConnectionConfig> {
    let store = read_store(path.as_ref())?;
    let config = store.connections.get(key).ok_or_else(|| {
        connection_store_error(
            ErrorCode::ConnectionStoreNotFound,
            format!("connection key: {key}"),
        )
    })?;
    let saved_secrets = config.saved_secrets;
    let auth = resolve_secret_field(
        secrets,
        key,
        saved_secrets,
        transient,
        SecretField::RedisAuth,
    )?;
    let ssh_options = match &config.ssh_options {
        Some(ssh) => Some(SshOptions {
            host: ssh.host.clone(),
            port: ssh.port,
            username: ssh.username.clone(),
            password: resolve_secret_field(
                secrets,
                key,
                saved_secrets,
                transient,
                SecretField::SshPassword,
            )?,
            privatekey: ssh.privatekey.clone(),
            privatekeybookmark: ssh.privatekeybookmark.clone(),
            passphrase: resolve_secret_field(
                secrets,
                key,
                saved_secrets,
                transient,
                SecretField::SshPassphrase,
            )?,
            timeout: ssh.timeout,
        }),
        None => None,
    };
    let sentinel_options = match &config.sentinel_options {
        Some(sentinel) => Some(SentinelOptions {
            master_name: sentinel.master_name.clone(),
            node_password: resolve_secret_field(
                secrets,
                key,
                saved_secrets,
                transient,
                SecretField::SentinelNodePassword,
            )?,
        }),
        None => None,
    };

    Ok(ConnectionConfig {
        host: config.host.clone(),
        port: config.port,
        auth,
        username: config.username.clone(),
        db: db.or(config.db),
        name: config.name.clone(),
        separator: config.separator.clone(),
        connection_read_only: config.connection_read_only,
        cluster: config.cluster,
        ssl_options: config.ssl_options.clone(),
        ssh_options,
        sentinel_options,
    })
}

pub fn migrate_legacy_connections(
    path: impl AsRef<Path>,
    secrets: &dyn CredentialStore,
    payload: Value,
) -> AppResult<ConnectionMigrationResult> {
    let path = path.as_ref();
    let store = read_store(path)?;
    let mut known_keys = store.connections.keys().cloned().collect::<Vec<_>>();
    let mut result = ConnectionMigrationResult {
        migrated: Vec::new(),
        migrated_indexes: Vec::new(),
        skipped: Vec::new(),
        failed: Vec::new(),
    };

    for (source_index, fallback_key, value) in legacy_items(payload) {
        let item_key = value
            .get("key")
            .and_then(Value::as_str)
            .filter(|key| !key.trim().is_empty())
            .map(str::to_string)
            .or(fallback_key);
        let failure_key = item_key.clone().unwrap_or_else(|| "<unknown>".into());
        let mut draft = match serde_json::from_value::<ConnectionSaveDraft>(value) {
            Ok(draft) => draft,
            Err(_) => {
                result.failed.push(failure_key);
                continue;
            }
        };
        if draft.key.as_deref().is_none_or(|key| key.trim().is_empty()) {
            draft.key = item_key;
        }
        let key = draft
            .key
            .clone()
            .filter(|key| !key.trim().is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        draft.key = Some(key.clone());

        if known_keys.iter().any(|known| known == &key) {
            result.skipped.push(key);
            continue;
        }

        // 旧版迁移绝不静默丢密码：密钥链不可用时照旧回滚并计入 failed。
        match save_connection_inner(path, secrets, draft, false) {
            Ok(_) => {
                known_keys.push(key.clone());
                result.migrated.push(key);
                if let Some(index) = source_index {
                    result.migrated_indexes.push(index);
                }
            }
            Err(_) => result.failed.push(key),
        }
    }

    Ok(result)
}

fn read_store(path: &Path) -> AppResult<StoredConnections> {
    if !path.exists() {
        return Ok(StoredConnections::default());
    }

    let raw = fs::read_to_string(path).map_err(|err| {
        connection_store_error(ErrorCode::ConnectionStoreLoadFailed, err.to_string())
    })?;
    if raw.trim().is_empty() {
        return Ok(StoredConnections::default());
    }

    serde_json::from_str(&raw).map_err(|err| {
        connection_store_error(ErrorCode::ConnectionStoreLoadFailed, err.to_string())
    })
}

fn write_store(path: &Path, store: &StoredConnections) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            connection_store_error(ErrorCode::ConnectionStoreSaveFailed, err.to_string())
        })?;
    }

    let raw = serde_json::to_string_pretty(store).map_err(|err| {
        connection_store_error(ErrorCode::ConnectionStoreSaveFailed, err.to_string())
    })?;
    fs::write(path, raw).map_err(|err| {
        connection_store_error(ErrorCode::ConnectionStoreSaveFailed, err.to_string())
    })
}

fn collect_summaries(
    store: &mut StoredConnections,
    secrets: &dyn CredentialStore,
) -> (Vec<ConnectionSummary>, bool) {
    let mut dirty = false;
    let mut summaries = store
        .connections
        .iter_mut()
        .map(|(key, config)| {
            let (flags, backfilled) = resolve_or_backfill_flags(secrets, key, config);
            dirty |= backfilled;
            summary_for(key, config, flags)
        })
        .collect::<Vec<_>>();
    summaries.sort_by(|left, right| {
        let left_order = left.order.unwrap_or(i64::MAX);
        let right_order = right.order.unwrap_or(i64::MAX);
        left_order
            .cmp(&right_order)
            .then_with(|| left.key.cmp(&right.key))
    });
    (summaries, dirty)
}

fn summary_for(
    key: &str,
    config: &StoredConnectionConfig,
    flags: SavedSecrets,
) -> ConnectionSummary {
    ConnectionSummary {
        key: key.to_string(),
        name: config
            .name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("{}@{}", config.host, config.port)),
        host: config.host.clone(),
        port: config.port,
        username: config.username.clone(),
        ssh_host: config.ssh_options.as_ref().map(|ssh| ssh.host.clone()),
        ssh_port: config.ssh_options.as_ref().map(|ssh| ssh.port),
        ssh_username: config.ssh_options.as_ref().map(|ssh| ssh.username.clone()),
        sentinel_master_name: config
            .sentinel_options
            .as_ref()
            .map(|sentinel| sentinel.master_name.clone()),
        order: config.order,
        color: config.color.clone(),
        cluster: config.cluster.unwrap_or(false),
        readonly: config.connection_read_only.unwrap_or(false),
        ssh_enabled: config.ssh_options.is_some(),
        tls_enabled: config.ssl_options.is_some(),
        sentinel_enabled: config.sentinel_options.is_some(),
        has_auth: flags.redis_auth,
        has_ssh_password: config.ssh_options.is_some() && flags.ssh_password,
        has_ssh_passphrase: config.ssh_options.is_some() && flags.ssh_passphrase,
        has_sentinel_node_password: config.sentinel_options.is_some()
            && flags.sentinel_node_password,
        has_tls_key: config
            .ssl_options
            .as_ref()
            .and_then(|options| non_blank(options.key.as_deref()))
            .is_some(),
        has_tls_cert: config
            .ssl_options
            .as_ref()
            .and_then(|options| non_blank(options.cert.as_deref()))
            .is_some(),
        has_tls_ca: config
            .ssl_options
            .as_ref()
            .and_then(|options| non_blank(options.ca.as_deref()))
            .is_some(),
    }
}

fn field_applicable(config: &StoredConnectionConfig, field: SecretField) -> bool {
    match field {
        SecretField::RedisAuth => true,
        SecretField::SshPassword | SecretField::SshPassphrase => config.ssh_options.is_some(),
        SecretField::SentinelNodePassword => config.sentinel_options.is_some(),
    }
}

fn probe_saved_secrets(
    secrets: &dyn CredentialStore,
    key: &str,
    config: &StoredConnectionConfig,
) -> AppResult<SavedSecrets> {
    let mut flags = SavedSecrets::default();
    for field in SecretField::all() {
        if field_applicable(config, field) {
            flags.set(field, secrets.get_secret(key, field)?.is_some());
        }
    }
    Ok(flags)
}

fn resolve_or_backfill_flags(
    secrets: &dyn CredentialStore,
    key: &str,
    config: &mut StoredConnectionConfig,
) -> (SavedSecrets, bool) {
    if let Some(flags) = config.saved_secrets {
        return (flags, false);
    }
    match probe_saved_secrets(secrets, key, config) {
        Ok(flags) => {
            config.saved_secrets = Some(flags);
            (flags, true)
        }
        Err(_) => (SavedSecrets::default(), false),
    }
}

fn resolve_secret_field(
    secrets: &dyn CredentialStore,
    key: &str,
    saved_secrets: Option<SavedSecrets>,
    transient: Option<&TransientSecrets>,
    field: SecretField,
) -> AppResult<Option<String>> {
    if let Some(secret) = transient.and_then(|t| t.get(field)) {
        return Ok(Some(secret.to_string()));
    }
    match saved_secrets {
        Some(flags) => {
            if !flags.get(field) {
                return Ok(None);
            }
            match secrets.get_secret(key, field)? {
                Some(secret) => Ok(Some(secret)),
                None => Err(AppError::coded(ErrorCode::ConnectionStoreSecretMissing)
                    .arg("field", field.ipc_name())
                    .into()),
            }
        }
        None => secrets.get_secret(key, field),
    }
}

fn redacted_ssh_draft(ssh: &StoredSshOptions) -> ConnectionStoreSshDraft {
    ConnectionStoreSshDraft {
        host: ssh.host.clone(),
        port: ssh.port,
        username: ssh.username.clone(),
        password: None,
        clear_password: None,
        privatekey: ssh.privatekey.clone(),
        privatekeybookmark: ssh.privatekeybookmark.clone(),
        passphrase: None,
        clear_passphrase: None,
        timeout: ssh.timeout,
    }
}

fn redacted_sentinel_draft(sentinel: &StoredSentinelOptions) -> ConnectionStoreSentinelDraft {
    ConnectionStoreSentinelDraft {
        master_name: sentinel.master_name.clone(),
        node_password: None,
        clear_node_password: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SecretAction {
    Set(String),
    Clear,
    Keep,
}

struct SecretMutation {
    field: SecretField,
    rollback: Option<String>,
    target: Option<String>,
}

fn classify_secret(value: Option<&str>, clear: bool) -> SecretAction {
    if clear {
        SecretAction::Clear
    } else if let Some(secret) = non_blank(value) {
        SecretAction::Set(secret.to_string())
    } else {
        SecretAction::Keep
    }
}

fn secret_action(draft: &ConnectionSaveDraft, field: SecretField) -> SecretAction {
    match field {
        SecretField::RedisAuth => {
            classify_secret(draft.auth.as_deref(), draft.clear_auth.unwrap_or(false))
        }
        SecretField::SshPassword => match &draft.ssh_options {
            Some(ssh) => {
                classify_secret(ssh.password.as_deref(), ssh.clear_password.unwrap_or(false))
            }
            None => SecretAction::Clear,
        },
        SecretField::SshPassphrase => match &draft.ssh_options {
            Some(ssh) => classify_secret(
                ssh.passphrase.as_deref(),
                ssh.clear_passphrase.unwrap_or(false),
            ),
            None => SecretAction::Clear,
        },
        SecretField::SentinelNodePassword => match &draft.sentinel_options {
            Some(sentinel) => classify_secret(
                sentinel.node_password.as_deref(),
                sentinel.clear_node_password.unwrap_or(false),
            ),
            None => SecretAction::Clear,
        },
    }
}

fn compute_new_flags(
    previous_flags: SavedSecrets,
    actions: &[(SecretField, SecretAction); 4],
) -> SavedSecrets {
    let mut flags = SavedSecrets::default();
    for (field, action) in actions {
        let next = match action {
            SecretAction::Set(_) => true,
            SecretAction::Clear => false,
            SecretAction::Keep => previous_flags.get(*field),
        };
        flags.set(*field, next);
    }
    flags
}

const fn secret_field_index(field: SecretField) -> usize {
    match field {
        SecretField::RedisAuth => 0,
        SecretField::SshPassword => 1,
        SecretField::SshPassphrase => 2,
        SecretField::SentinelNodePassword => 3,
    }
}

struct SavePlan {
    stored_flags: Option<SavedSecrets>,
    actual_flags: SavedSecrets,
    unsaved_secrets: Vec<SecretField>,
    mutations: Vec<SecretMutation>,
}

struct MutationOutcome {
    applied_indices: Vec<usize>,
    degraded_set: Vec<SecretField>,
    degraded_clear: Vec<SecretField>,
}

fn prepare_save_plan(
    secrets: &dyn CredentialStore,
    key: &str,
    draft: &ConnectionSaveDraft,
    previous_config: Option<&StoredConnectionConfig>,
    allow_degrade: bool,
) -> AppResult<SavePlan> {
    let actions = SecretField::all().map(|field| (field, secret_action(draft, field)));

    match previous_config {
        None => {
            let planned_flags = compute_new_flags(SavedSecrets::default(), &actions);
            validate_draft(draft, planned_flags)?;
            let mut mutations = Vec::new();
            for (field, action) in actions {
                if let SecretAction::Set(val) = action {
                    mutations.push(SecretMutation {
                        field,
                        rollback: None,
                        target: Some(val),
                    });
                }
            }
            Ok(SavePlan {
                stored_flags: Some(planned_flags),
                actual_flags: planned_flags,
                unsaved_secrets: Vec::new(),
                mutations,
            })
        }
        Some(prev) => match prev.saved_secrets {
            Some(prev_flags) => {
                let planned_flags = compute_new_flags(prev_flags, &actions);
                validate_draft(draft, planned_flags)?;
                let mut actual_flags = planned_flags;
                let mut unsaved_secrets = Vec::new();
                let mut mutations = Vec::new();
                for (field, action) in actions {
                    let had_secret = prev_flags.get(field);
                    match action {
                        SecretAction::Keep => {}
                        SecretAction::Clear => {
                            if had_secret {
                                match secrets.get_secret(key, field) {
                                    Ok(Some(old)) => mutations.push(SecretMutation {
                                        field,
                                        rollback: Some(old),
                                        target: None,
                                    }),
                                    Ok(None) => {}
                                    Err(err)
                                        if allow_degrade
                                            && err.code()
                                                == ErrorCode::ConnectionStoreSecretUnavailable =>
                                    {
                                        actual_flags.set(field, false);
                                    }
                                    Err(err) => return Err(err),
                                }
                            }
                        }
                        SecretAction::Set(val) => {
                            if had_secret {
                                match secrets.get_secret(key, field) {
                                    Ok(old) => {
                                        if old.as_deref() != Some(val.as_str()) {
                                            mutations.push(SecretMutation {
                                                field,
                                                rollback: old,
                                                target: Some(val),
                                            });
                                        }
                                    }
                                    Err(err)
                                        if allow_degrade
                                            && err.code()
                                                == ErrorCode::ConnectionStoreSecretUnavailable =>
                                    {
                                        actual_flags.set(field, false);
                                        unsaved_secrets.push(field);
                                    }
                                    Err(err) => return Err(err),
                                }
                            } else {
                                mutations.push(SecretMutation {
                                    field,
                                    rollback: None,
                                    target: Some(val),
                                });
                            }
                        }
                    }
                }
                Ok(SavePlan {
                    stored_flags: Some(actual_flags),
                    actual_flags,
                    unsaved_secrets,
                    mutations,
                })
            }
            // 旧配置缺省 savedSecrets：先按旧规则探测适用字段，补齐 Keep 的标志并拿到回滚值。
            None => {
                let mut probed: [Option<String>; 4] = [None, None, None, None];
                let mut probe_unavailable = [false; 4];
                let mut prev_flags = SavedSecrets::default();
                let mut validation_prev_flags = SavedSecrets::default();
                let mut unprobed_keep = false;
                for (index, (field, action)) in actions.iter().enumerate() {
                    if field_applicable(prev, *field) {
                        match secrets.get_secret(key, *field) {
                            Ok(old) => {
                                let present = old.is_some();
                                prev_flags.set(*field, present);
                                validation_prev_flags.set(*field, present);
                                probed[index] = old;
                            }
                            Err(err)
                                if allow_degrade
                                    && err.code()
                                        == ErrorCode::ConnectionStoreSecretUnavailable =>
                            {
                                probe_unavailable[index] = true;
                                if matches!(action, SecretAction::Keep) {
                                    unprobed_keep = true;
                                    validation_prev_flags.set(*field, true);
                                }
                            }
                            Err(err) => return Err(err),
                        }
                    }
                }
                let validation_flags = compute_new_flags(validation_prev_flags, &actions);
                validate_draft(draft, validation_flags)?;
                let mut actual_flags = compute_new_flags(prev_flags, &actions);
                let mut unsaved_secrets = Vec::new();
                let mut mutations = Vec::new();
                for ((field, action), (old, unavailable)) in actions
                    .into_iter()
                    .zip(probed.into_iter().zip(probe_unavailable))
                {
                    match action {
                        SecretAction::Keep => {}
                        SecretAction::Clear => {
                            if unavailable {
                                actual_flags.set(field, false);
                            } else if old.is_some() {
                                mutations.push(SecretMutation {
                                    field,
                                    rollback: old,
                                    target: None,
                                });
                            }
                        }
                        SecretAction::Set(val) => {
                            if unavailable {
                                actual_flags.set(field, false);
                                unsaved_secrets.push(field);
                            } else if old.as_deref() != Some(val.as_str()) {
                                mutations.push(SecretMutation {
                                    field,
                                    rollback: old,
                                    target: Some(val),
                                });
                            }
                        }
                    }
                }
                Ok(SavePlan {
                    stored_flags: (!unprobed_keep).then_some(actual_flags),
                    actual_flags,
                    unsaved_secrets,
                    mutations,
                })
            }
        },
    }
}

fn apply_secret_mutations(
    secrets: &dyn CredentialStore,
    key: &str,
    mutations: &[SecretMutation],
    allow_degrade: bool,
) -> AppResult<MutationOutcome> {
    let mut applied_indices = Vec::new();
    let mut degraded_set = Vec::new();
    let mut degraded_clear = Vec::new();

    for (index, mutation) in mutations.iter().enumerate() {
        match write_secret_state(secrets, key, mutation.field, mutation.target.as_deref()) {
            Ok(()) => applied_indices.push(index),
            Err(err)
                if allow_degrade && err.code() == ErrorCode::ConnectionStoreSecretUnavailable =>
            {
                if mutation.target.is_some() {
                    degraded_set.push(mutation.field);
                } else {
                    degraded_clear.push(mutation.field);
                }
            }
            Err(err) => {
                rollback_applied_mutations(secrets, key, mutations, &applied_indices);
                return Err(err);
            }
        }
    }

    Ok(MutationOutcome {
        applied_indices,
        degraded_set,
        degraded_clear,
    })
}

fn rollback_applied_mutations(
    secrets: &dyn CredentialStore,
    key: &str,
    mutations: &[SecretMutation],
    applied_indices: &[usize],
) {
    for &index in applied_indices.iter().rev() {
        let previous = &mutations[index];
        let _ = write_secret_state(secrets, key, previous.field, previous.rollback.as_deref());
    }
}

fn write_secret_state(
    secrets: &dyn CredentialStore,
    key: &str,
    field: SecretField,
    value: Option<&str>,
) -> AppResult<()> {
    match value {
        Some(value) => secrets.set_secret(key, field, value),
        None => secrets.delete_secret(key, field),
    }
}

fn rollback_config(
    path: &Path,
    store: &mut StoredConnections,
    key: &str,
    previous_config: Option<StoredConnectionConfig>,
) {
    match previous_config {
        Some(previous_config) => {
            store.connections.insert(key.to_string(), previous_config);
        }
        None => {
            store.connections.remove(key);
        }
    }
    let _ = write_store(path, store);
}

fn stored_from_draft(
    draft: &ConnectionSaveDraft,
    saved_secrets: Option<SavedSecrets>,
) -> StoredConnectionConfig {
    StoredConnectionConfig {
        name: draft.name.clone(),
        host: draft.host.clone(),
        port: draft.port,
        username: draft.username.clone(),
        db: draft.db,
        separator: draft.separator.clone(),
        connection_read_only: draft.connection_read_only,
        cluster: draft.cluster,
        color: draft.color.clone(),
        order: draft.order,
        ssl_options: draft.ssl_options.clone(),
        ssh_options: draft.ssh_options.clone().map(|ssh| StoredSshOptions {
            host: ssh.host,
            port: ssh.port,
            username: ssh.username,
            privatekey: ssh.privatekey,
            privatekeybookmark: ssh.privatekeybookmark,
            timeout: ssh.timeout,
        }),
        sentinel_options: draft
            .sentinel_options
            .clone()
            .map(|sentinel| StoredSentinelOptions {
                master_name: sentinel.master_name,
            }),
        saved_secrets,
    }
}

fn validate_draft(draft: &ConnectionSaveDraft, saved_secrets: SavedSecrets) -> AppResult<()> {
    // 与打开连接时的校验（`config::build_connection_plan`）同一组 code
    let invalid = |code: ErrorCode| Err(AppError::coded(code).into());
    if draft.host.trim().is_empty() {
        return invalid(ErrorCode::ConfigHostRequired);
    }
    if draft.cluster.unwrap_or(false) && draft.sentinel_options.is_some() {
        return invalid(ErrorCode::ConfigClusterWithSentinel);
    }
    if let Some(ssh) = &draft.ssh_options {
        if ssh.host.trim().is_empty() || ssh.username.trim().is_empty() {
            return invalid(ErrorCode::ConfigSshHostRequired);
        }
        if !saved_secrets.ssh_password && non_blank(ssh.privatekey.as_deref()).is_none() {
            return invalid(ErrorCode::ConfigSshAuthRequired);
        }
    }
    if let Some(sentinel) = &draft.sentinel_options {
        if sentinel.master_name.trim().is_empty() {
            return invalid(ErrorCode::ConfigSentinelMasterRequired);
        }
    }

    Ok(())
}

fn legacy_items(payload: Value) -> Vec<(Option<usize>, Option<String>, Value)> {
    match payload {
        Value::Array(items) => items
            .into_iter()
            .enumerate()
            .map(|(index, item)| (Some(index), None, item))
            .collect(),
        Value::Object(map) => map
            .into_iter()
            .map(|(key, value)| (None, Some(key), value))
            .collect(),
        other => vec![(None, None, other)],
    }
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use crate::error::{AppResult, ErrorArg};
    use crate::models::{
        ConnectionSaveDraft, ConnectionStoreSentinelDraft, ConnectionStoreSshDraft, SslOptions,
    };
    use crate::services::credential_store::{
        secret_unavailable_error, CredentialStore, MemoryCredentialStore, SecretField,
    };
    use tempfile::{NamedTempFile, TempDir};

    #[derive(Clone, Default)]
    struct FailingCredentialStore {
        secrets: Arc<Mutex<HashMap<(String, SecretField), String>>>,
        fail_set_field: Option<SecretField>,
        fail_delete_field: Option<SecretField>,
    }

    impl FailingCredentialStore {
        fn fail_on_set(field: SecretField) -> Self {
            Self {
                secrets: Arc::default(),
                fail_set_field: Some(field),
                fail_delete_field: None,
            }
        }

        fn fail_on_delete(field: SecretField) -> Self {
            Self {
                secrets: Arc::default(),
                fail_set_field: None,
                fail_delete_field: Some(field),
            }
        }
    }

    impl CredentialStore for FailingCredentialStore {
        fn get_secret(
            &self,
            connection_key: &str,
            field: SecretField,
        ) -> AppResult<Option<String>> {
            Ok(self
                .secrets
                .lock()
                .unwrap()
                .get(&(connection_key.to_string(), field))
                .cloned())
        }

        fn set_secret(
            &self,
            connection_key: &str,
            field: SecretField,
            value: &str,
        ) -> AppResult<()> {
            if self.fail_set_field == Some(field) {
                return Err(connection_store_error(
                    ErrorCode::ConnectionStoreSecretWriteFailed,
                    format!("forced failure for {}", field.as_str()),
                ));
            }

            self.secrets
                .lock()
                .unwrap()
                .insert((connection_key.to_string(), field), value.to_string());
            Ok(())
        }

        fn delete_secret(&self, connection_key: &str, field: SecretField) -> AppResult<()> {
            if self.fail_delete_field == Some(field) {
                return Err(connection_store_error(
                    ErrorCode::ConnectionStoreSecretDeleteFailed,
                    format!("forced failure for {}", field.as_str()),
                ));
            }

            self.secrets
                .lock()
                .unwrap()
                .remove(&(connection_key.to_string(), field));
            Ok(())
        }
    }

    fn temp_store_path() -> NamedTempFile {
        NamedTempFile::new().expect("temp store file should be created")
    }

    fn draft(key: Option<&str>) -> ConnectionSaveDraft {
        ConnectionSaveDraft {
            key: key.map(str::to_string),
            name: Some("Production Redis".into()),
            host: "redis.local".into(),
            port: 6380,
            username: Some("default".into()),
            db: Some(2),
            separator: Some(":".into()),
            connection_read_only: Some(true),
            cluster: Some(false),
            color: Some("#2f80ed".into()),
            order: Some(7),
            auth: Some("redis-secret".into()),
            clear_auth: None,
            ssl_options: Some(SslOptions {
                key: Some("tls-key".into()),
                cert: Some("tls-cert".into()),
                ca: Some("tls-ca".into()),
                servername: Some("redis-sni.local".into()),
                insecure: Some(true),
            }),
            ssh_options: Some(ConnectionStoreSshDraft {
                host: "bastion.local".into(),
                port: 22,
                username: "ops".into(),
                password: Some("ssh-password".into()),
                clear_password: None,
                privatekey: Some("fixtures/id_ed25519".into()),
                privatekeybookmark: Some("bookmark".into()),
                passphrase: Some("ssh-passphrase".into()),
                clear_passphrase: None,
                timeout: Some(30),
            }),
            sentinel_options: Some(ConnectionStoreSentinelDraft {
                master_name: "mymaster".into(),
                node_password: Some("sentinel-secret".into()),
                clear_node_password: None,
            }),
        }
    }

    #[test]
    fn save_lists_redacted_summary_and_edit_draft_without_secret_plaintext() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();

        let saved = save_connection(path.path(), &secrets, draft(Some("conn-1"))).unwrap();
        assert!(saved.unsaved_secrets.is_empty());
        let summary = saved.summary;
        let summaries = list_connections(path.path(), &secrets).unwrap();
        let edit = get_connection(path.path(), &secrets, "conn-1").unwrap();
        let raw_file = std::fs::read_to_string(path.path()).unwrap();

        assert_eq!(summary.key, "conn-1");
        assert_eq!(summaries, vec![summary.clone()]);
        assert_eq!(summary.name, "Production Redis");
        assert_eq!(summary.ssh_host.as_deref(), Some("bastion.local"));
        assert_eq!(summary.ssh_port, Some(22));
        assert_eq!(summary.ssh_username.as_deref(), Some("ops"));
        assert_eq!(summary.sentinel_master_name.as_deref(), Some("mymaster"));
        assert!(!summary.cluster);
        assert!(summary.readonly);
        assert!(summary.ssh_enabled);
        assert!(summary.tls_enabled);
        assert!(summary.sentinel_enabled);
        assert!(summary.has_auth);
        assert!(summary.has_ssh_password);
        assert!(summary.has_ssh_passphrase);
        assert!(summary.has_sentinel_node_password);
        assert!(summary.has_tls_key);
        assert!(summary.has_tls_cert);
        assert!(summary.has_tls_ca);

        assert_eq!(edit.key.as_deref(), Some("conn-1"));
        assert_eq!(edit.auth, None);
        assert_eq!(edit.ssh_options.as_ref().unwrap().password, None);
        assert_eq!(edit.ssh_options.as_ref().unwrap().passphrase, None);
        assert_eq!(edit.sentinel_options.as_ref().unwrap().node_password, None);
        assert!(edit.has_auth);
        assert!(edit.has_ssh_password);
        assert!(edit.has_ssh_passphrase);
        assert!(edit.has_sentinel_node_password);

        assert!(!raw_file.contains("redis-secret"));
        assert!(!raw_file.contains("ssh-password"));
        assert!(!raw_file.contains("ssh-passphrase"));
        assert!(!raw_file.contains("sentinel-secret"));
        assert!(raw_file.contains("\"savedSecrets\""));
    }

    #[test]
    fn blank_secret_update_preserves_existing_secret_and_clear_flag_deletes_it() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        save_connection(path.path(), &secrets, draft(Some("conn-1"))).unwrap();

        let mut update = draft(Some("conn-1"));
        update.auth = Some("  ".into());
        update.ssh_options.as_mut().unwrap().password = Some("".into());
        update.ssh_options.as_mut().unwrap().passphrase = None;
        update.sentinel_options.as_mut().unwrap().node_password = Some("   ".into());
        let saved = save_connection(path.path(), &secrets, update).unwrap();
        assert!(saved.unsaved_secrets.is_empty());
        let summary = saved.summary;

        assert!(summary.has_auth);
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("redis-secret")
        );
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::SshPassword)
                .unwrap()
                .as_deref(),
            Some("ssh-password")
        );
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::SshPassphrase)
                .unwrap()
                .as_deref(),
            Some("ssh-passphrase")
        );
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::SentinelNodePassword)
                .unwrap()
                .as_deref(),
            Some("sentinel-secret")
        );

        let mut clear = draft(Some("conn-1"));
        clear.auth = None;
        clear.clear_auth = Some(true);
        clear.ssh_options.as_mut().unwrap().password = None;
        clear.ssh_options.as_mut().unwrap().clear_password = Some(true);
        clear.ssh_options.as_mut().unwrap().passphrase = None;
        clear.ssh_options.as_mut().unwrap().clear_passphrase = Some(true);
        clear.sentinel_options.as_mut().unwrap().node_password = None;
        clear.sentinel_options.as_mut().unwrap().clear_node_password = Some(true);
        let saved = save_connection(path.path(), &secrets, clear).unwrap();
        assert!(saved.unsaved_secrets.is_empty());
        let summary = saved.summary;

        assert!(!summary.has_auth);
        assert!(!summary.has_ssh_password);
        assert!(!summary.has_ssh_passphrase);
        assert!(!summary.has_sentinel_node_password);
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap(),
            None
        );
    }

    #[test]
    fn save_secret_write_failure_rolls_back_config_and_partial_secrets() {
        let path = temp_store_path();
        let secrets = FailingCredentialStore::fail_on_set(SecretField::SshPassword);

        let err = save_connection(path.path(), &secrets, draft(Some("conn-1"))).unwrap_err();

        assert_eq!(err.payload().code, "connection_store.secret_write_failed");
        assert!(list_connections(path.path(), &secrets).unwrap().is_empty());
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap(),
            None
        );
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::SshPassword)
                .unwrap(),
            None
        );
    }

    #[test]
    fn edit_secret_write_failure_restores_previous_config_and_secret_snapshot() {
        let path = temp_store_path();
        let mut secrets = FailingCredentialStore::default();
        save_connection(path.path(), &secrets, draft(Some("conn-1"))).unwrap();
        secrets.fail_set_field = Some(SecretField::SshPassword);

        let mut update = draft(Some("conn-1"));
        update.name = Some("Changed".into());
        update.auth = Some("new-redis-secret".into());
        update.ssh_options.as_mut().unwrap().password = Some("new-ssh-secret".into());
        let err = save_connection(path.path(), &secrets, update).unwrap_err();

        assert_eq!(err.payload().code, "connection_store.secret_write_failed");
        let edit = get_connection(path.path(), &secrets, "conn-1").unwrap();
        assert_eq!(edit.name.as_deref(), Some("Production Redis"));
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("redis-secret")
        );
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::SshPassword)
                .unwrap()
                .as_deref(),
            Some("ssh-password")
        );
    }

    #[test]
    fn migration_secret_write_failure_rolls_back_config_and_partial_secrets() {
        let path = temp_store_path();
        let secrets = FailingCredentialStore::fail_on_set(SecretField::SshPassword);
        let payload = serde_json::json!([
            {
                "key": "legacy-1",
                "host": "legacy.local",
                "port": 6379,
                "auth": "legacy-secret",
                "sshOptions": {
                    "host": "bastion.local",
                    "port": 22,
                    "username": "ops",
                    "password": "ssh-secret"
                }
            }
        ]);

        let result = migrate_legacy_connections(path.path(), &secrets, payload).unwrap();

        assert!(result.migrated.is_empty());
        assert_eq!(result.failed, vec!["legacy-1"]);
        assert!(list_connections(path.path(), &secrets).unwrap().is_empty());
        assert_eq!(
            secrets
                .get_secret("legacy-1", SecretField::RedisAuth)
                .unwrap(),
            None
        );
    }

    #[test]
    fn save_write_failure_uses_save_failed_and_does_not_write_orphan_secrets() {
        let parent_file = temp_store_path();
        let path = parent_file.path().join("connections.json");
        let secrets = MemoryCredentialStore::default();

        let err = save_connection(&path, &secrets, draft(Some("conn-1"))).unwrap_err();

        assert_eq!(err.payload().code, "connection_store.save_failed");
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap(),
            None
        );
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::SshPassword)
                .unwrap(),
            None
        );
    }

    #[test]
    fn migration_write_failure_records_failure_without_orphan_secrets() {
        let parent_file = temp_store_path();
        let path = parent_file.path().join("connections.json");
        let secrets = MemoryCredentialStore::default();
        let payload = serde_json::json!([
            {
                "key": "legacy-1",
                "host": "legacy.local",
                "port": 6379,
                "auth": "legacy-secret"
            }
        ]);

        let result = migrate_legacy_connections(&path, &secrets, payload).unwrap();

        assert!(result.migrated.is_empty());
        assert_eq!(result.failed, vec!["legacy-1"]);
        assert_eq!(
            secrets
                .get_secret("legacy-1", SecretField::RedisAuth)
                .unwrap(),
            None
        );
    }

    #[test]
    fn load_failure_uses_load_failed_code() {
        let path = temp_store_path();
        std::fs::write(path.path(), "{ not json").unwrap();
        let secrets = MemoryCredentialStore::default();

        let err = list_connections(path.path(), &secrets).unwrap_err();

        assert_eq!(err.payload().code, "connection_store.load_failed");
    }

    #[test]
    fn invalid_save_config_names_the_problem_and_does_not_write_secret() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        let mut invalid = draft(Some("conn-1"));
        invalid.host = "  ".into();

        let err = save_connection(path.path(), &secrets, invalid).unwrap_err();

        assert_eq!(err.payload().code, "config.host_required");
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap(),
            None
        );
        assert!(list_connections(path.path(), &secrets).unwrap().is_empty());
    }

    #[test]
    fn invalid_ssh_save_config_requires_auth_method() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        let mut invalid = draft(Some("conn-1"));
        let ssh = invalid.ssh_options.as_mut().unwrap();
        ssh.password = None;
        ssh.privatekey = Some(" ".into());

        let err = save_connection(path.path(), &secrets, invalid).unwrap_err();

        assert_eq!(err.payload().code, "config.ssh_auth_required");
    }

    #[test]
    fn delete_connection_removes_config_and_related_secrets() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        save_connection(path.path(), &secrets, draft(Some("conn-1"))).unwrap();
        save_connection(path.path(), &secrets, draft(Some("conn-2"))).unwrap();

        delete_connection(path.path(), &secrets, "conn-1").unwrap();

        let summaries = list_connections(path.path(), &secrets).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].key, "conn-2");
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap(),
            None
        );
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::SshPassword)
                .unwrap(),
            None
        );
        assert_eq!(
            secrets
                .get_secret("conn-2", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("redis-secret")
        );
    }

    #[test]
    fn delete_secret_failure_keeps_config_for_retry() {
        let path = temp_store_path();
        let secrets = FailingCredentialStore::fail_on_delete(SecretField::RedisAuth);
        save_connection(path.path(), &secrets, draft(Some("conn-1"))).unwrap();

        let err = delete_connection(path.path(), &secrets, "conn-1").unwrap_err();

        assert_eq!(err.payload().code, "connection_store.secret_delete_failed");
        assert_eq!(list_connections(path.path(), &secrets).unwrap().len(), 1);
        assert_eq!(
            secrets
                .get_secret("conn-1", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("redis-secret")
        );
    }

    #[test]
    fn legacy_migration_handles_object_payload_and_is_idempotent() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        let payload = serde_json::json!({
            "legacy-1": {
                "host": "legacy.local",
                "port": 6379,
                "name": "Legacy Redis",
                "auth": "legacy-secret",
                "sshOptions": {
                    "host": "bastion.local",
                    "port": 2222,
                    "username": "deploy",
                    "password": "ssh-secret",
                    "passphrase": "phrase-secret"
                },
                "sentinelOptions": {
                    "masterName": "mymaster",
                    "nodePassword": "node-secret"
                }
            }
        });

        let first = migrate_legacy_connections(path.path(), &secrets, payload.clone()).unwrap();
        let second = migrate_legacy_connections(path.path(), &secrets, payload).unwrap();

        assert_eq!(first.migrated, vec!["legacy-1"]);
        assert!(first.skipped.is_empty());
        assert!(first.failed.is_empty());
        assert!(second.migrated.is_empty());
        assert_eq!(second.skipped, vec!["legacy-1"]);
        assert!(second.failed.is_empty());
        assert_eq!(
            secrets
                .get_secret("legacy-1", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("legacy-secret")
        );
        assert_eq!(
            secrets
                .get_secret("legacy-1", SecretField::SshPassword)
                .unwrap()
                .as_deref(),
            Some("ssh-secret")
        );
        assert_eq!(
            secrets
                .get_secret("legacy-1", SecretField::SshPassphrase)
                .unwrap()
                .as_deref(),
            Some("phrase-secret")
        );
        assert_eq!(
            secrets
                .get_secret("legacy-1", SecretField::SentinelNodePassword)
                .unwrap()
                .as_deref(),
            Some("node-secret")
        );
    }

    #[test]
    fn keyless_legacy_array_migration_reports_persisted_generated_key() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        let payload = serde_json::json!([
            {
                "host": "legacy.local",
                "port": 6379,
                "auth": "legacy-secret"
            }
        ]);

        let result = migrate_legacy_connections(path.path(), &secrets, payload).unwrap();
        let returned_key = result.migrated[0].clone();
        let summaries = list_connections(path.path(), &secrets).unwrap();

        assert_eq!(result.migrated.len(), 1);
        assert_eq!(result.migrated_indexes, vec![0]);
        assert!(result.skipped.is_empty());
        assert!(result.failed.is_empty());
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].key, returned_key);
        assert_eq!(
            secrets
                .get_secret(&returned_key, SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("legacy-secret")
        );
    }

    #[test]
    fn resolve_connection_config_injects_secrets_and_db() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        save_connection(path.path(), &secrets, draft(Some("conn-1"))).unwrap();

        let config =
            resolve_connection_config(path.path(), &secrets, "conn-1", Some(12), None).unwrap();

        assert_eq!(config.host, "redis.local");
        assert_eq!(config.port, 6380);
        assert_eq!(config.db, Some(12));
        assert_eq!(config.auth.as_deref(), Some("redis-secret"));
        assert_eq!(
            config.ssh_options.as_ref().unwrap().password.as_deref(),
            Some("ssh-password")
        );
        assert_eq!(
            config.ssh_options.as_ref().unwrap().passphrase.as_deref(),
            Some("ssh-passphrase")
        );
        assert_eq!(
            config
                .sentinel_options
                .as_ref()
                .unwrap()
                .node_password
                .as_deref(),
            Some("sentinel-secret")
        );
    }

    #[test]
    fn reorder_connections_updates_order() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        let mut first = draft(Some("a"));
        first.order = Some(10);
        let mut second = draft(Some("b"));
        second.order = Some(20);
        save_connection(path.path(), &secrets, first).unwrap();
        save_connection(path.path(), &secrets, second).unwrap();

        let summaries =
            reorder_connections(path.path(), &secrets, vec!["b".into(), "a".into()]).unwrap();

        assert_eq!(
            summaries
                .iter()
                .map(|summary| summary.key.as_str())
                .collect::<Vec<_>>(),
            vec!["b", "a"]
        );
        assert_eq!(summaries[0].order, Some(0));
        assert_eq!(summaries[1].order, Some(1));
    }

    #[test]
    fn malformed_legacy_item_records_failure_without_blocking_valid_items() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        let payload = serde_json::json!([
            {
                "key": "valid",
                "host": "redis.local",
                "port": 6379,
                "auth": "valid-secret"
            },
            {
                "key": "bad",
                "host": "missing-port"
            }
        ]);

        let result = migrate_legacy_connections(path.path(), &secrets, payload).unwrap();

        assert_eq!(result.migrated, vec!["valid"]);
        assert!(result.skipped.is_empty());
        assert_eq!(result.failed, vec!["bad"]);
        assert_eq!(list_connections(path.path(), &secrets).unwrap().len(), 1);
        assert_eq!(
            secrets
                .get_secret("valid", SecretField::RedisAuth)
                .unwrap()
                .as_deref(),
            Some("valid-secret")
        );
    }

    #[test]
    fn semantically_invalid_legacy_item_records_failure_without_secret_plaintext() {
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        let payload = serde_json::json!([
            {
                "key": "valid",
                "host": "redis.local",
                "port": 6379
            },
            {
                "key": "invalid",
                "host": "redis.local",
                "port": 6379,
                "cluster": true,
                "auth": "invalid-secret",
                "sentinelOptions": {
                    "masterName": "mymaster",
                    "nodePassword": "node-secret"
                }
            }
        ]);

        let result = migrate_legacy_connections(path.path(), &secrets, payload).unwrap();

        assert_eq!(result.migrated, vec!["valid"]);
        assert_eq!(result.failed, vec!["invalid"]);
        assert!(!result.failed.iter().any(|entry| entry.contains("secret")));
        assert_eq!(
            secrets
                .get_secret("invalid", SecretField::RedisAuth)
                .unwrap(),
            None
        );
        assert_eq!(list_connections(path.path(), &secrets).unwrap().len(), 1);
    }

    #[test]
    fn directory_path_load_failure_uses_load_failed_code() {
        let dir = TempDir::new().unwrap();
        let secrets = MemoryCredentialStore::default();

        let err = list_connections(dir.path(), &secrets).unwrap_err();

        assert_eq!(err.payload().code, "connection_store.load_failed");
    }

    #[derive(Clone, Default)]
    struct CountingCredentialStore {
        secrets: Arc<Mutex<HashMap<(String, SecretField), String>>>,
        gets: Arc<Mutex<Vec<(String, SecretField)>>>,
        sets: Arc<Mutex<Vec<(String, SecretField)>>>,
        deletes: Arc<Mutex<Vec<(String, SecretField)>>>,
        fail_all: bool,
        unavailable_all: bool,
        fail_keys: Vec<String>,
        fail_read_field: Option<SecretField>,
        fail_set_field: Option<SecretField>,
        unavailable_set_field: Option<SecretField>,
        unavailable_delete_field: Option<SecretField>,
    }

    impl CountingCredentialStore {
        fn always_failing() -> Self {
            Self {
                fail_all: true,
                ..Self::default()
            }
        }

        fn always_unavailable() -> Self {
            Self {
                unavailable_all: true,
                ..Self::default()
            }
        }

        fn insert_raw(&self, key: &str, field: SecretField, value: &str) {
            self.secrets
                .lock()
                .unwrap()
                .insert((key.to_string(), field), value.to_string());
        }

        fn read_raw(&self, key: &str, field: SecretField) -> Option<String> {
            self.secrets
                .lock()
                .unwrap()
                .get(&(key.to_string(), field))
                .cloned()
        }

        fn get_calls(&self) -> Vec<(String, SecretField)> {
            self.gets.lock().unwrap().clone()
        }

        fn set_calls(&self) -> Vec<(String, SecretField)> {
            self.sets.lock().unwrap().clone()
        }

        fn delete_calls(&self) -> Vec<(String, SecretField)> {
            self.deletes.lock().unwrap().clone()
        }

        fn total_calls(&self) -> usize {
            self.gets.lock().unwrap().len()
                + self.sets.lock().unwrap().len()
                + self.deletes.lock().unwrap().len()
        }

        fn reset_counts(&self) {
            self.gets.lock().unwrap().clear();
            self.sets.lock().unwrap().clear();
            self.deletes.lock().unwrap().clear();
        }
    }

    impl CredentialStore for CountingCredentialStore {
        fn get_secret(
            &self,
            connection_key: &str,
            field: SecretField,
        ) -> AppResult<Option<String>> {
            self.gets
                .lock()
                .unwrap()
                .push((connection_key.to_string(), field));
            if self.unavailable_all
                || self.fail_all
                || self.fail_keys.iter().any(|k| k == connection_key)
            {
                return Err(secret_unavailable_error("keyring unavailable".into()));
            }
            if self.fail_read_field == Some(field) {
                return Err(connection_store_error(
                    ErrorCode::ConnectionStoreSecretReadFailed,
                    "forced read failure".into(),
                ));
            }
            Ok(self
                .secrets
                .lock()
                .unwrap()
                .get(&(connection_key.to_string(), field))
                .cloned())
        }

        fn set_secret(
            &self,
            connection_key: &str,
            field: SecretField,
            value: &str,
        ) -> AppResult<()> {
            self.sets
                .lock()
                .unwrap()
                .push((connection_key.to_string(), field));
            if self.unavailable_all || self.unavailable_set_field == Some(field) {
                return Err(secret_unavailable_error("keyring unavailable".into()));
            }
            if self.fail_all
                || self.fail_keys.iter().any(|k| k == connection_key)
                || self.fail_set_field == Some(field)
            {
                return Err(connection_store_error(
                    ErrorCode::ConnectionStoreSecretWriteFailed,
                    "forced write failure".into(),
                ));
            }
            self.secrets
                .lock()
                .unwrap()
                .insert((connection_key.to_string(), field), value.to_string());
            Ok(())
        }

        fn delete_secret(&self, connection_key: &str, field: SecretField) -> AppResult<()> {
            self.deletes
                .lock()
                .unwrap()
                .push((connection_key.to_string(), field));
            if self.unavailable_all || self.unavailable_delete_field == Some(field) {
                return Err(secret_unavailable_error("keyring unavailable".into()));
            }
            if self.fail_all || self.fail_keys.iter().any(|k| k == connection_key) {
                return Err(connection_store_error(
                    ErrorCode::ConnectionStoreSecretDeleteFailed,
                    "forced delete failure".into(),
                ));
            }
            self.secrets
                .lock()
                .unwrap()
                .remove(&(connection_key.to_string(), field));
            Ok(())
        }
    }

    fn plain_draft(key: Option<&str>) -> ConnectionSaveDraft {
        ConnectionSaveDraft {
            key: key.map(str::to_string),
            name: Some("Local Redis".into()),
            host: "127.0.0.1".into(),
            port: 6379,
            username: None,
            db: None,
            separator: None,
            connection_read_only: None,
            cluster: None,
            color: None,
            order: None,
            auth: None,
            clear_auth: None,
            ssl_options: None,
            ssh_options: None,
            sentinel_options: None,
        }
    }

    #[test]
    fn broken_keyring_allows_list_get_reorder_save_and_delete_with_zero_calls() {
        let path = temp_store_path();
        let healthy = MemoryCredentialStore::default();
        let mut with_secret = draft(Some("with-secret"));
        with_secret.ssh_options.as_mut().unwrap().privatekey = None;
        with_secret.ssh_options.as_mut().unwrap().passphrase = None;
        with_secret.sentinel_options = None;
        save_connection(path.path(), &healthy, with_secret).unwrap();

        let broken = CountingCredentialStore::always_failing();

        // 新建无密码连接：零密钥链调用
        let created =
            save_connection(path.path(), &broken, plain_draft(Some("no-secret"))).unwrap();
        assert!(created.unsaved_secrets.is_empty());
        assert!(!created.summary.has_auth);
        assert_eq!(broken.total_calls(), 0);

        // 列表与编辑读取：零密钥链调用，且标志准确
        let listed = list_connections(path.path(), &broken).unwrap();
        assert_eq!(listed.len(), 2);
        let listed_secret = listed.iter().find(|s| s.key == "with-secret").unwrap();
        assert!(listed_secret.has_auth);
        assert!(listed_secret.has_ssh_password);
        assert!(!listed_secret.has_ssh_passphrase);
        let edit_secret = get_connection(path.path(), &broken, "with-secret").unwrap();
        assert!(edit_secret.has_auth);
        assert!(edit_secret.has_ssh_password);
        assert_eq!(broken.total_calls(), 0);

        // 排序：零密钥链调用
        let reordered = reorder_connections(
            path.path(),
            &broken,
            vec!["no-secret".into(), "with-secret".into()],
        )
        .unwrap();
        assert_eq!(reordered[0].key, "no-secret");
        assert_eq!(broken.total_calls(), 0);

        // 编辑无密码连接与保留已有密码（含 SSH 无私钥、靠 savedSecrets.sshPassword 通过校验）的元数据：零密钥链调用
        let mut edit_plain = plain_draft(Some("no-secret"));
        edit_plain.name = Some("Renamed Plain".into());
        save_connection(path.path(), &broken, edit_plain).unwrap();

        let mut edit_meta = draft(Some("with-secret"));
        edit_meta.name = Some("Renamed Secret".into());
        edit_meta.auth = None;
        edit_meta.ssh_options.as_mut().unwrap().password = None;
        edit_meta.ssh_options.as_mut().unwrap().privatekey = None;
        edit_meta.ssh_options.as_mut().unwrap().passphrase = None;
        edit_meta.sentinel_options = None;
        let updated = save_connection(path.path(), &broken, edit_meta).unwrap();
        assert!(updated.unsaved_secrets.is_empty());
        assert_eq!(updated.summary.name, "Renamed Secret");
        assert!(updated.summary.has_auth);
        assert!(updated.summary.has_ssh_password);
        assert_eq!(broken.total_calls(), 0);

        // 删除无密码连接：零密钥链调用
        delete_connection(path.path(), &broken, "no-secret").unwrap();
        assert_eq!(broken.total_calls(), 0);
        assert_eq!(list_connections(path.path(), &broken).unwrap().len(), 1);
        assert_eq!(broken.total_calls(), 0);
    }

    #[test]
    fn legacy_list_backfills_saved_secrets_and_subsequent_calls_skip_keyring() {
        let path = temp_store_path();
        let legacy_json = serde_json::json!({
            "connections": {
                "plain": {
                    "name": "Plain",
                    "host": "127.0.0.1",
                    "port": 6379
                },
                "full": {
                    "name": "Full",
                    "host": "redis.local",
                    "port": 6380,
                    "sshOptions": {
                        "host": "bastion.local",
                        "port": 22,
                        "username": "ops"
                    },
                    "sentinelOptions": {
                        "masterName": "mymaster"
                    }
                }
            }
        });
        std::fs::write(
            path.path(),
            serde_json::to_string_pretty(&legacy_json).unwrap(),
        )
        .unwrap();

        let secrets = CountingCredentialStore::default();
        secrets.insert_raw("plain", SecretField::RedisAuth, "p-auth");
        secrets.insert_raw("full", SecretField::SshPassword, "s-pass");
        secrets.insert_raw("full", SecretField::SentinelNodePassword, "n-pass");

        let summaries = list_connections(path.path(), &secrets).unwrap();
        let plain = summaries.iter().find(|s| s.key == "plain").unwrap();
        assert!(plain.has_auth);
        assert!(!plain.has_ssh_password);

        let full = summaries.iter().find(|s| s.key == "full").unwrap();
        assert!(!full.has_auth);
        assert!(full.has_ssh_password);
        assert!(!full.has_ssh_passphrase);
        assert!(full.has_sentinel_node_password);

        // plain 没开 SSH / 哨兵，只探测了 RedisAuth
        let plain_gets: Vec<_> = secrets
            .get_calls()
            .into_iter()
            .filter(|(k, _)| k == "plain")
            .collect();
        assert_eq!(plain_gets, vec![("plain".into(), SecretField::RedisAuth)]);

        // 磁盘已回填 savedSecrets
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert_eq!(
            on_disk["connections"]["plain"]["savedSecrets"],
            serde_json::json!({
                "redisAuth": true,
                "sshPassword": false,
                "sshPassphrase": false,
                "sentinelNodePassword": false
            })
        );
        assert_eq!(
            on_disk["connections"]["full"]["savedSecrets"],
            serde_json::json!({
                "redisAuth": false,
                "sshPassword": true,
                "sshPassphrase": false,
                "sentinelNodePassword": true
            })
        );

        // 之后即使密钥链完全不可用，列表、读取与排序也零调用通过
        let broken = CountingCredentialStore::always_failing();
        assert_eq!(list_connections(path.path(), &broken).unwrap().len(), 2);
        assert!(
            get_connection(path.path(), &broken, "full")
                .unwrap()
                .has_ssh_password
        );
        reorder_connections(path.path(), &broken, vec!["full".into(), "plain".into()]).unwrap();
        assert_eq!(broken.total_calls(), 0);
    }

    #[test]
    fn legacy_list_partial_failure_degrades_failed_entry_and_backfills_others() {
        let path = temp_store_path();
        let legacy_json = serde_json::json!({
            "connections": {
                "broken-conn": {
                    "host": "broken.local",
                    "port": 6379
                },
                "ok-conn": {
                    "host": "ok.local",
                    "port": 6379
                }
            }
        });
        std::fs::write(
            path.path(),
            serde_json::to_string_pretty(&legacy_json).unwrap(),
        )
        .unwrap();

        let mut secrets = CountingCredentialStore {
            fail_keys: vec!["broken-conn".into()],
            ..Default::default()
        };
        secrets.insert_raw("broken-conn", SecretField::RedisAuth, "hidden-secret");
        secrets.insert_raw("ok-conn", SecretField::RedisAuth, "ok-secret");

        let summaries = list_connections(path.path(), &secrets).unwrap();
        let broken_summary = summaries.iter().find(|s| s.key == "broken-conn").unwrap();
        let ok_summary = summaries.iter().find(|s| s.key == "ok-conn").unwrap();
        assert!(!broken_summary.has_auth);
        assert!(ok_summary.has_auth);

        // 磁盘上 ok-conn 已回填，broken-conn 保持缺省等待下次重试
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert!(on_disk["connections"]["ok-conn"]
            .get("savedSecrets")
            .is_some());
        assert!(on_disk["connections"]["broken-conn"]
            .get("savedSecrets")
            .is_none());

        // 密钥链恢复后再次列表：只补 broken-conn，不再读 ok-conn
        secrets.fail_keys.clear();
        secrets.reset_counts();
        let summaries = list_connections(path.path(), &secrets).unwrap();
        assert!(
            summaries
                .iter()
                .find(|s| s.key == "broken-conn")
                .unwrap()
                .has_auth
        );
        assert_eq!(
            secrets.get_calls(),
            vec![("broken-conn".into(), SecretField::RedisAuth)]
        );
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert_eq!(
            on_disk["connections"]["broken-conn"]["savedSecrets"]["redisAuth"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn legacy_get_connection_backfills_on_success_and_degrades_on_failure() {
        let path = temp_store_path();
        let legacy_json = serde_json::json!({
            "connections": {
                "conn-a": { "host": "a.local", "port": 6379 },
                "conn-b": { "host": "b.local", "port": 6379 }
            }
        });
        std::fs::write(
            path.path(),
            serde_json::to_string_pretty(&legacy_json).unwrap(),
        )
        .unwrap();

        let broken = CountingCredentialStore::always_failing();
        let degraded = get_connection(path.path(), &broken, "conn-b").unwrap();
        assert!(!degraded.has_auth);
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert!(on_disk["connections"]["conn-b"]
            .get("savedSecrets")
            .is_none());

        let healthy = CountingCredentialStore::default();
        healthy.insert_raw("conn-a", SecretField::RedisAuth, "a-secret");
        let loaded = get_connection(path.path(), &healthy, "conn-a").unwrap();
        assert!(loaded.has_auth);
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert_eq!(
            on_disk["connections"]["conn-a"]["savedSecrets"]["redisAuth"],
            serde_json::json!(true)
        );
        assert!(on_disk["connections"]["conn-b"]
            .get("savedSecrets")
            .is_none());

        // 回填后不再碰密钥链
        broken.reset_counts();
        assert!(
            get_connection(path.path(), &broken, "conn-a")
                .unwrap()
                .has_auth
        );
        assert_eq!(broken.total_calls(), 0);
    }

    #[test]
    fn legacy_reorder_connections_backfills_healthy_and_tolerates_failure() {
        let path = temp_store_path();
        let legacy_json = serde_json::json!({
            "connections": {
                "a": { "host": "a.local", "port": 6379 },
                "b": { "host": "b.local", "port": 6379 }
            }
        });
        std::fs::write(
            path.path(),
            serde_json::to_string_pretty(&legacy_json).unwrap(),
        )
        .unwrap();

        let secrets = CountingCredentialStore {
            fail_keys: vec!["b".into()],
            ..Default::default()
        };
        secrets.insert_raw("a", SecretField::RedisAuth, "a-secret");

        let summaries =
            reorder_connections(path.path(), &secrets, vec!["b".into(), "a".into()]).unwrap();
        assert_eq!(summaries[0].key, "b");
        assert!(!summaries[0].has_auth);
        assert_eq!(summaries[1].key, "a");
        assert!(summaries[1].has_auth);

        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert_eq!(on_disk["connections"]["b"]["order"], serde_json::json!(0));
        assert!(on_disk["connections"]["b"].get("savedSecrets").is_none());
        assert_eq!(on_disk["connections"]["a"]["order"], serde_json::json!(1));
        assert_eq!(
            on_disk["connections"]["a"]["savedSecrets"]["redisAuth"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn legacy_save_connection_backfills_keep_fields_accurately() {
        let path = temp_store_path();
        let legacy_json = serde_json::json!({
            "connections": {
                "legacy": {
                    "name": "Old",
                    "host": "redis.local",
                    "port": 6379,
                    "sshOptions": {
                        "host": "bastion.local",
                        "port": 22,
                        "username": "ops"
                    },
                    "sentinelOptions": {
                        "masterName": "mymaster"
                    }
                }
            }
        });
        std::fs::write(
            path.path(),
            serde_json::to_string_pretty(&legacy_json).unwrap(),
        )
        .unwrap();

        let secrets = CountingCredentialStore::default();
        secrets.insert_raw("legacy", SecretField::RedisAuth, "r-secret");
        secrets.insert_raw("legacy", SecretField::SshPassword, "s-secret");

        let update = ConnectionSaveDraft {
            key: Some("legacy".into()),
            name: Some("Renamed".into()),
            host: "redis.local".into(),
            port: 6379,
            username: None,
            db: None,
            separator: None,
            connection_read_only: None,
            cluster: None,
            color: None,
            order: None,
            auth: None,
            clear_auth: None,
            ssl_options: None,
            ssh_options: Some(ConnectionStoreSshDraft {
                host: "bastion.local".into(),
                port: 22,
                username: "ops".into(),
                password: None,
                clear_password: None,
                privatekey: None,
                privatekeybookmark: None,
                passphrase: None,
                clear_passphrase: None,
                timeout: None,
            }),
            sentinel_options: Some(ConnectionStoreSentinelDraft {
                master_name: "mymaster".into(),
                node_password: None,
                clear_node_password: None,
            }),
        };

        let saved = save_connection(path.path(), &secrets, update).unwrap();
        assert!(saved.unsaved_secrets.is_empty());
        let summary = saved.summary;
        assert!(summary.has_auth);
        assert!(summary.has_ssh_password);
        assert!(!summary.has_ssh_passphrase);
        assert!(!summary.has_sentinel_node_password);
        assert!(secrets.set_calls().is_empty());
        assert!(secrets.delete_calls().is_empty());

        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert_eq!(
            on_disk["connections"]["legacy"]["savedSecrets"],
            serde_json::json!({
                "redisAuth": true,
                "sshPassword": true,
                "sshPassphrase": false,
                "sentinelNodePassword": false
            })
        );
    }

    #[test]
    fn resolve_connection_config_skips_false_flags_reports_secret_missing_and_never_writes() {
        // 校验 SecretField::ipc_name 与 serde 序列化一致
        for field in SecretField::all() {
            assert_eq!(
                serde_json::to_value(field).unwrap(),
                serde_json::json!(field.ipc_name())
            );
        }

        // 全部标志为 false 时打开不碰密钥链
        let plain_path = temp_store_path();
        let broken = CountingCredentialStore::always_failing();
        save_connection(plain_path.path(), &broken, plain_draft(Some("plain"))).unwrap();
        let resolved_plain =
            resolve_connection_config(plain_path.path(), &broken, "plain", None, None).unwrap();
        assert_eq!(resolved_plain.auth, None);
        assert_eq!(broken.total_calls(), 0);

        // 标志为 true 但密钥链里条目被删：每个字段都报 secret_missing 并带精确 field 参数，且绝不回写文件
        let path = temp_store_path();
        let secrets = MemoryCredentialStore::default();
        save_connection(path.path(), &secrets, draft(Some("conn-1"))).unwrap();
        let before_file = std::fs::read_to_string(path.path()).unwrap();

        let cases = [
            (SecretField::RedisAuth, "redis-secret", "redisAuth"),
            (SecretField::SshPassword, "ssh-password", "sshPassword"),
            (
                SecretField::SshPassphrase,
                "ssh-passphrase",
                "sshPassphrase",
            ),
            (
                SecretField::SentinelNodePassword,
                "sentinel-secret",
                "sentinelNodePassword",
            ),
        ];
        for (field, original, expected_name) in cases {
            secrets.delete_secret("conn-1", field).unwrap();
            let err =
                resolve_connection_config(path.path(), &secrets, "conn-1", None, None).unwrap_err();
            let payload = err.payload();
            assert_eq!(payload.code, "connection_store.secret_missing");
            assert_eq!(
                payload.args.get("field"),
                Some(&ErrorArg::Text(expected_name.into()))
            );
            assert_eq!(std::fs::read_to_string(path.path()).unwrap(), before_file);
            secrets.set_secret("conn-1", field, original).unwrap();
        }

        // 旧配置缺省 savedSecrets 时，密钥链里返回 None 照旧当「没设密码」，不报 secret_missing，也不回写文件
        let legacy_path = temp_store_path();
        let legacy_json = serde_json::json!({
            "connections": {
                "legacy": {
                    "host": "redis.local",
                    "port": 6379,
                    "sshOptions": {
                        "host": "bastion.local",
                        "port": 22,
                        "username": "ops",
                        "privatekey": "fixtures/id_ed25519"
                    },
                    "sentinelOptions": {
                        "masterName": "mymaster"
                    }
                }
            }
        });
        let legacy_raw = serde_json::to_string_pretty(&legacy_json).unwrap();
        std::fs::write(legacy_path.path(), &legacy_raw).unwrap();

        let empty = MemoryCredentialStore::default();
        let resolved_legacy =
            resolve_connection_config(legacy_path.path(), &empty, "legacy", None, None).unwrap();
        assert_eq!(resolved_legacy.auth, None);
        assert_eq!(resolved_legacy.ssh_options.as_ref().unwrap().password, None);
        assert_eq!(
            resolved_legacy.ssh_options.as_ref().unwrap().passphrase,
            None
        );
        assert_eq!(
            resolved_legacy
                .sentinel_options
                .as_ref()
                .unwrap()
                .node_password,
            None
        );
        assert_eq!(
            std::fs::read_to_string(legacy_path.path()).unwrap(),
            legacy_raw
        );
    }

    #[test]
    fn save_connection_avoids_unnecessary_keyring_calls() {
        let path = temp_store_path();
        let secrets = CountingCredentialStore::default();

        // 首次保存只有 redisAuth 与 sshPassword，无 passphrase / sentinel
        let mut initial = draft(Some("conn-1"));
        initial.ssh_options.as_mut().unwrap().privatekey = None;
        initial.ssh_options.as_mut().unwrap().passphrase = None;
        initial.sentinel_options = None;
        save_connection(path.path(), &secrets, initial).unwrap();
        // 新建保存绝不先读密钥链，只写两个非空秘密
        assert!(secrets.get_calls().is_empty());
        assert_eq!(
            secrets.set_calls(),
            vec![
                ("conn-1".into(), SecretField::RedisAuth),
                ("conn-1".into(), SecretField::SshPassword),
            ]
        );
        assert!(secrets.delete_calls().is_empty());

        // 清除本就为 false 的字段 + Keep 已有秘密：零调用
        secrets.reset_counts();
        let mut noop = draft(Some("conn-1"));
        noop.auth = None;
        noop.ssh_options.as_mut().unwrap().password = None;
        noop.ssh_options.as_mut().unwrap().privatekey = None;
        noop.ssh_options.as_mut().unwrap().passphrase = None;
        noop.ssh_options.as_mut().unwrap().clear_passphrase = Some(true);
        noop.sentinel_options = None;
        save_connection(path.path(), &secrets, noop).unwrap();
        assert_eq!(secrets.total_calls(), 0);

        // 校验失败（清除唯一 SSH 密码且没有私钥）：在读回滚值前就失败，零调用
        secrets.reset_counts();
        let mut invalid_clear = draft(Some("conn-1"));
        invalid_clear.auth = None;
        invalid_clear.ssh_options.as_mut().unwrap().password = None;
        invalid_clear.ssh_options.as_mut().unwrap().clear_password = Some(true);
        invalid_clear.ssh_options.as_mut().unwrap().privatekey = None;
        invalid_clear.ssh_options.as_mut().unwrap().passphrase = None;
        invalid_clear.sentinel_options = None;
        let err = save_connection(path.path(), &secrets, invalid_clear).unwrap_err();
        assert_eq!(err.payload().code, "config.ssh_auth_required");
        assert_eq!(secrets.total_calls(), 0);

        // 去掉整个 SSH 段：只读并删 sshPassword，不碰 redisAuth / sshPassphrase / sentinel
        secrets.reset_counts();
        let mut drop_ssh = plain_draft(Some("conn-1"));
        drop_ssh.sentinel_options = Some(ConnectionStoreSentinelDraft {
            master_name: "mymaster".into(),
            node_password: None,
            clear_node_password: None,
        });
        let saved = save_connection(path.path(), &secrets, drop_ssh).unwrap();
        assert!(saved.unsaved_secrets.is_empty());
        let summary = saved.summary;
        assert!(summary.has_auth);
        assert!(!summary.has_ssh_password);
        assert!(!summary.has_sentinel_node_password);
        assert_eq!(
            secrets.get_calls(),
            vec![("conn-1".into(), SecretField::SshPassword)]
        );
        assert!(secrets.set_calls().is_empty());
        assert_eq!(
            secrets.delete_calls(),
            vec![("conn-1".into(), SecretField::SshPassword)]
        );

        // 去掉没有密码的 Sentinel 段：零调用
        secrets.reset_counts();
        let drop_sentinel = plain_draft(Some("conn-1"));
        save_connection(path.path(), &secrets, drop_sentinel).unwrap();
        assert_eq!(secrets.total_calls(), 0);

        // 写入与现有值相同的 redisAuth：只读一次，跳过 set_secret
        secrets.reset_counts();
        let mut same_auth = plain_draft(Some("conn-1"));
        same_auth.auth = Some("redis-secret".into());
        save_connection(path.path(), &secrets, same_auth).unwrap();
        assert_eq!(
            secrets.get_calls(),
            vec![("conn-1".into(), SecretField::RedisAuth)]
        );
        assert!(secrets.set_calls().is_empty());
        assert!(secrets.delete_calls().is_empty());

        // 给原本 flag == false 的字段设新值：直接 set，不先 get
        secrets.reset_counts();
        let mut add_sentinel_secret = plain_draft(Some("conn-1"));
        add_sentinel_secret.sentinel_options = Some(ConnectionStoreSentinelDraft {
            master_name: "mymaster".into(),
            node_password: Some("new-node-pass".into()),
            clear_node_password: None,
        });
        save_connection(path.path(), &secrets, add_sentinel_secret).unwrap();
        assert!(secrets.get_calls().is_empty());
        assert_eq!(
            secrets.set_calls(),
            vec![("conn-1".into(), SecretField::SentinelNodePassword)]
        );
    }

    #[test]
    fn save_connection_rollback_restores_only_mutated_fields() {
        let path = temp_store_path();
        let mut secrets = CountingCredentialStore::default();
        let mut initial = draft(Some("conn-1"));
        initial.sentinel_options = None;
        save_connection(path.path(), &secrets, initial).unwrap();

        secrets.fail_set_field = Some(SecretField::SshPassword);
        secrets.reset_counts();

        // 清除 redisAuth（会先删掉），改写 sshPassword（会失败），sshPassphrase 保持 Keep
        let mut update = draft(Some("conn-1"));
        update.auth = None;
        update.clear_auth = Some(true);
        update.ssh_options.as_mut().unwrap().password = Some("new-ssh".into());
        update.ssh_options.as_mut().unwrap().passphrase = None;
        update.sentinel_options = None;

        let err = save_connection(path.path(), &secrets, update).unwrap_err();
        assert_eq!(err.payload().code, "connection_store.secret_write_failed");

        // redisAuth 已恢复，sshPassword 维持原值，sshPassphrase 从头到尾没被碰过
        assert_eq!(
            secrets
                .read_raw("conn-1", SecretField::RedisAuth)
                .as_deref(),
            Some("redis-secret")
        );
        assert_eq!(
            secrets
                .read_raw("conn-1", SecretField::SshPassword)
                .as_deref(),
            Some("ssh-password")
        );
        assert_eq!(
            secrets
                .read_raw("conn-1", SecretField::SshPassphrase)
                .as_deref(),
            Some("ssh-passphrase")
        );
        assert!(!secrets
            .get_calls()
            .iter()
            .any(|(_, f)| *f == SecretField::SshPassphrase));
        assert!(!secrets
            .set_calls()
            .iter()
            .any(|(_, f)| *f == SecretField::SshPassphrase));
        assert!(!secrets
            .delete_calls()
            .iter()
            .any(|(_, f)| *f == SecretField::SshPassphrase));

        // 磁盘配置已回滚，savedSecrets.redisAuth 仍为 true
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert_eq!(
            on_disk["connections"]["conn-1"]["savedSecrets"]["redisAuth"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn delete_connection_only_deletes_true_flags_and_legacy_deletes_all() {
        let path = temp_store_path();
        let secrets = CountingCredentialStore::default();

        let mut auth_only = plain_draft(Some("auth-only"));
        auth_only.auth = Some("only-secret".into());
        save_connection(path.path(), &secrets, auth_only).unwrap();

        secrets.reset_counts();
        delete_connection(path.path(), &secrets, "auth-only").unwrap();
        assert_eq!(
            secrets.delete_calls(),
            vec![("auth-only".into(), SecretField::RedisAuth)]
        );
        assert!(secrets.get_calls().is_empty());

        // 旧配置缺省 savedSecrets：仍全删四个字段
        let legacy_json = serde_json::json!({
            "connections": {
                "legacy": { "host": "127.0.0.1", "port": 6379 }
            }
        });
        std::fs::write(
            path.path(),
            serde_json::to_string_pretty(&legacy_json).unwrap(),
        )
        .unwrap();
        secrets.reset_counts();
        delete_connection(path.path(), &secrets, "legacy").unwrap();
        assert_eq!(
            secrets.delete_calls(),
            SecretField::all()
                .into_iter()
                .map(|field| ("legacy".into(), field))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn save_degrades_on_secret_unavailable_for_new_connection_and_clears_disk_flags() {
        let path = temp_store_path();
        let unavailable = CountingCredentialStore::always_unavailable();

        let saved = save_connection(path.path(), &unavailable, draft(Some("conn-1"))).unwrap();
        assert_eq!(
            saved.unsaved_secrets,
            vec![
                SecretField::RedisAuth,
                SecretField::SshPassword,
                SecretField::SshPassphrase,
                SecretField::SentinelNodePassword,
            ]
        );
        assert!(!saved.summary.has_auth);
        assert!(!saved.summary.has_ssh_password);
        assert!(!saved.summary.has_ssh_passphrase);
        assert!(!saved.summary.has_sentinel_node_password);

        // 校验 JSON 契约（camelCase）
        let serialized = serde_json::to_value(&saved).unwrap();
        assert_eq!(
            serialized["unsavedSecrets"],
            serde_json::json!([
                "redisAuth",
                "sshPassword",
                "sshPassphrase",
                "sentinelNodePassword"
            ])
        );

        // 磁盘上的配置已保存，且 savedSecrets 全为 false、不落明文密码
        let raw_file = std::fs::read_to_string(path.path()).unwrap();
        assert!(!raw_file.contains("redis-secret"));
        assert!(!raw_file.contains("ssh-password"));
        assert!(!raw_file.contains("ssh-passphrase"));
        assert!(!raw_file.contains("sentinel-secret"));
        let on_disk: Value = serde_json::from_str(&raw_file).unwrap();
        assert_eq!(
            on_disk["connections"]["conn-1"]["savedSecrets"],
            serde_json::json!({
                "redisAuth": false,
                "sshPassword": false,
                "sshPassphrase": false,
                "sentinelNodePassword": false
            })
        );

        // 仅用密码鉴权的 SSH 新连接同样可以通过校验并降级保存
        let mut ssh_password_only = draft(Some("ssh-only"));
        ssh_password_only.auth = None;
        ssh_password_only.ssh_options.as_mut().unwrap().privatekey = None;
        ssh_password_only.ssh_options.as_mut().unwrap().passphrase = None;
        ssh_password_only.sentinel_options = None;
        let saved_ssh = save_connection(path.path(), &unavailable, ssh_password_only).unwrap();
        assert_eq!(saved_ssh.unsaved_secrets, vec![SecretField::SshPassword]);
        assert!(!saved_ssh.summary.has_ssh_password);
    }

    #[test]
    fn edit_existing_connection_degrades_set_and_clear_under_secret_unavailable() {
        let path = temp_store_path();
        let healthy = MemoryCredentialStore::default();
        let mut initial = plain_draft(Some("conn-1"));
        initial.auth = Some("old-redis-secret".into());
        save_connection(path.path(), &healthy, initial).unwrap();

        let unavailable = CountingCredentialStore::always_unavailable();

        // 已有 has_auth == true，在密钥链不可用时改密码：配置保存，磁盘 redisAuth 置 false，unsaved_secrets == [RedisAuth]
        let mut change_pw = plain_draft(Some("conn-1"));
        change_pw.name = Some("Updated Name".into());
        change_pw.auth = Some("new-redis-secret".into());
        let saved = save_connection(path.path(), &unavailable, change_pw).unwrap();
        assert_eq!(saved.summary.name, "Updated Name");
        assert!(!saved.summary.has_auth);
        assert_eq!(saved.unsaved_secrets, vec![SecretField::RedisAuth]);
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert_eq!(
            on_disk["connections"]["conn-1"]["savedSecrets"]["redisAuth"],
            serde_json::json!(false)
        );

        // 重新用健康密钥链存回密码，再测清除密码时密钥链不可用：不进 unsaved_secrets，标志置 false
        let mut restore = plain_draft(Some("conn-1"));
        restore.auth = Some("restored-secret".into());
        save_connection(path.path(), &healthy, restore).unwrap();

        let mut clear_pw = plain_draft(Some("conn-1"));
        clear_pw.name = Some("Cleared Name".into());
        clear_pw.clear_auth = Some(true);
        let cleared = save_connection(path.path(), &unavailable, clear_pw).unwrap();
        assert_eq!(cleared.summary.name, "Cleared Name");
        assert!(!cleared.summary.has_auth);
        assert!(cleared.unsaved_secrets.is_empty());
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert_eq!(
            on_disk["connections"]["conn-1"]["savedSecrets"]["redisAuth"],
            serde_json::json!(false)
        );

        // 也测回滚读成功、delete_secret 返回 secret_unavailable 的分支
        let mut restore2 = plain_draft(Some("conn-1"));
        restore2.auth = Some("restored-secret-2".into());
        let mut partial_delete = CountingCredentialStore::default();
        save_connection(path.path(), &partial_delete, restore2).unwrap();
        partial_delete.unavailable_delete_field = Some(SecretField::RedisAuth);

        let mut clear_pw2 = plain_draft(Some("conn-1"));
        clear_pw2.clear_auth = Some(true);
        let cleared2 = save_connection(path.path(), &partial_delete, clear_pw2).unwrap();
        assert!(!cleared2.summary.has_auth);
        assert!(cleared2.unsaved_secrets.is_empty());
    }

    #[test]
    fn save_degrades_partially_when_only_one_field_hits_secret_unavailable() {
        let path = temp_store_path();
        let secrets = CountingCredentialStore {
            unavailable_set_field: Some(SecretField::SshPassword),
            ..Default::default()
        };

        let mut partial = draft(Some("conn-1"));
        partial.ssh_options.as_mut().unwrap().passphrase = None;
        partial.sentinel_options = None;
        let saved = save_connection(path.path(), &secrets, partial).unwrap();

        assert!(saved.summary.has_auth);
        assert!(!saved.summary.has_ssh_password);
        assert_eq!(saved.unsaved_secrets, vec![SecretField::SshPassword]);
        assert_eq!(
            secrets
                .read_raw("conn-1", SecretField::RedisAuth)
                .as_deref(),
            Some("redis-secret")
        );
        assert_eq!(secrets.read_raw("conn-1", SecretField::SshPassword), None);

        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert_eq!(
            on_disk["connections"]["conn-1"]["savedSecrets"],
            serde_json::json!({
                "redisAuth": true,
                "sshPassword": false,
                "sshPassphrase": false,
                "sentinelNodePassword": false
            })
        );
    }

    #[test]
    fn save_rolls_back_even_after_earlier_field_degraded_when_non_unavailable_error_occurs() {
        let path = temp_store_path();
        let secrets = CountingCredentialStore {
            unavailable_set_field: Some(SecretField::SshPassword),
            fail_set_field: Some(SecretField::SentinelNodePassword),
            ..Default::default()
        };

        let err = save_connection(path.path(), &secrets, draft(Some("conn-1"))).unwrap_err();
        assert_eq!(err.code(), ErrorCode::ConnectionStoreSecretWriteFailed);
        assert!(list_connections(path.path(), &secrets).unwrap().is_empty());
        assert_eq!(secrets.read_raw("conn-1", SecretField::RedisAuth), None);
        assert_eq!(secrets.read_raw("conn-1", SecretField::SshPassphrase), None);

        // 回滚读返回 secret_read_failed（非 secret_unavailable）时也不降级、直接报错
        let healthy = MemoryCredentialStore::default();
        let mut init = plain_draft(Some("conn-2"));
        init.auth = Some("orig".into());
        save_connection(path.path(), &healthy, init).unwrap();

        let read_fail = CountingCredentialStore {
            fail_read_field: Some(SecretField::RedisAuth),
            ..Default::default()
        };
        let mut update = plain_draft(Some("conn-2"));
        update.name = Some("Should Not Save".into());
        update.auth = Some("updated".into());
        let err = save_connection(path.path(), &read_fail, update).unwrap_err();
        assert_eq!(err.code(), ErrorCode::ConnectionStoreSecretReadFailed);
        assert_eq!(
            get_connection(path.path(), &healthy, "conn-2")
                .unwrap()
                .name
                .as_deref(),
            Some("Local Redis")
        );
    }

    #[test]
    fn legacy_edit_under_secret_unavailable_preserves_none_only_when_keep_could_not_be_probed() {
        let path = temp_store_path();
        let legacy_json = serde_json::json!({
            "connections": {
                "legacy-keep": {
                    "name": "Legacy Keep",
                    "host": "redis.local",
                    "port": 6379,
                    "sshOptions": {
                        "host": "bastion.local",
                        "port": 22,
                        "username": "ops"
                    }
                },
                "legacy-overwrite": {
                    "name": "Legacy Overwrite",
                    "host": "redis.local",
                    "port": 6379
                }
            }
        });
        std::fs::write(
            path.path(),
            serde_json::to_string_pretty(&legacy_json).unwrap(),
        )
        .unwrap();

        let unavailable = CountingCredentialStore::always_unavailable();

        // legacy-keep 保留 SSH 密码（Keep 探测不到），同时改写 Redis 密码：磁盘维持 savedSecrets 缺省，RedisAuth 进 unsaved_secrets
        let mut keep_draft = plain_draft(Some("legacy-keep"));
        keep_draft.name = Some("Renamed Legacy".into());
        keep_draft.auth = Some("new-redis-pw".into());
        keep_draft.ssh_options = Some(ConnectionStoreSshDraft {
            host: "bastion.local".into(),
            port: 22,
            username: "ops".into(),
            password: None,
            clear_password: None,
            privatekey: None,
            privatekeybookmark: None,
            passphrase: None,
            clear_passphrase: None,
            timeout: None,
        });
        let kept = save_connection(path.path(), &unavailable, keep_draft).unwrap();
        assert_eq!(kept.summary.name, "Renamed Legacy");
        assert_eq!(kept.unsaved_secrets, vec![SecretField::RedisAuth]);

        // legacy-overwrite 仅有一个适用字段 RedisAuth 且用户显式覆写（没有失败的 Keep 探测）：磁盘写入 savedSecrets = Some(all false)
        let mut overwrite_draft = plain_draft(Some("legacy-overwrite"));
        overwrite_draft.auth = Some("new-pw".into());
        let overwritten = save_connection(path.path(), &unavailable, overwrite_draft).unwrap();
        assert_eq!(overwritten.unsaved_secrets, vec![SecretField::RedisAuth]);

        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(path.path()).unwrap()).unwrap();
        assert!(on_disk["connections"]["legacy-keep"]
            .get("savedSecrets")
            .is_none());
        assert_eq!(
            on_disk["connections"]["legacy-overwrite"]["savedSecrets"],
            serde_json::json!({
                "redisAuth": false,
                "sshPassword": false,
                "sshPassphrase": false,
                "sentinelNodePassword": false
            })
        );
    }

    #[test]
    fn migration_does_not_degrade_on_secret_unavailable() {
        let path = temp_store_path();
        let unavailable = CountingCredentialStore::always_unavailable();
        let payload = serde_json::json!([
            {
                "key": "legacy-secret",
                "host": "legacy.local",
                "port": 6379,
                "auth": "legacy-secret-pw"
            }
        ]);

        let result = migrate_legacy_connections(path.path(), &unavailable, payload).unwrap();

        assert!(result.migrated.is_empty());
        assert!(result.migrated_indexes.is_empty());
        assert_eq!(result.failed, vec!["legacy-secret"]);
        assert!(list_connections(path.path(), &unavailable)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn resolve_connection_config_uses_transient_secrets_without_touching_keyring() {
        let path = temp_store_path();
        let healthy = MemoryCredentialStore::default();
        save_connection(path.path(), &healthy, draft(Some("conn-1"))).unwrap();

        // 1. 四个字段全部通过 transient 提供时，即使密钥链彻底不可用或为空，也零调用通过
        let full_transient: TransientSecrets = serde_json::from_value(serde_json::json!({
            "redisAuth": "temp-redis",
            "sshPassword": "temp-ssh",
            "sshPassphrase": "temp-phrase",
            "sentinelNodePassword": "temp-sentinel"
        }))
        .unwrap();

        let unavailable = CountingCredentialStore::always_unavailable();
        let resolved = resolve_connection_config(
            path.path(),
            &unavailable,
            "conn-1",
            Some(3),
            Some(&full_transient),
        )
        .unwrap();
        assert_eq!(unavailable.total_calls(), 0);
        assert_eq!(resolved.db, Some(3));
        assert_eq!(resolved.auth.as_deref(), Some("temp-redis"));
        assert_eq!(
            resolved.ssh_options.as_ref().unwrap().password.as_deref(),
            Some("temp-ssh")
        );
        assert_eq!(
            resolved.ssh_options.as_ref().unwrap().passphrase.as_deref(),
            Some("temp-phrase")
        );
        assert_eq!(
            resolved
                .sentinel_options
                .as_ref()
                .unwrap()
                .node_password
                .as_deref(),
            Some("temp-sentinel")
        );

        let empty_store = CountingCredentialStore::default();
        let resolved_over_missing = resolve_connection_config(
            path.path(),
            &empty_store,
            "conn-1",
            None,
            Some(&full_transient),
        )
        .unwrap();
        assert_eq!(empty_store.total_calls(), 0);
        assert_eq!(resolved_over_missing.auth.as_deref(), Some("temp-redis"));

        // 2. 部分 transient + 空白字段回退密钥链：sshPassword 走 transient，其余仍从密钥链读
        let backing = CountingCredentialStore::default();
        backing.insert_raw("conn-1", SecretField::RedisAuth, "stored-redis");
        backing.insert_raw("conn-1", SecretField::SshPassphrase, "stored-phrase");
        backing.insert_raw(
            "conn-1",
            SecretField::SentinelNodePassword,
            "stored-sentinel",
        );

        let partial_transient: TransientSecrets = serde_json::from_value(serde_json::json!({
            "redisAuth": "   ",
            "sshPassword": "temp-ssh-only"
        }))
        .unwrap();
        let partial_resolved = resolve_connection_config(
            path.path(),
            &backing,
            "conn-1",
            None,
            Some(&partial_transient),
        )
        .unwrap();
        assert_eq!(partial_resolved.auth.as_deref(), Some("stored-redis"));
        assert_eq!(
            partial_resolved
                .ssh_options
                .as_ref()
                .unwrap()
                .password
                .as_deref(),
            Some("temp-ssh-only")
        );
        assert_eq!(
            partial_resolved
                .ssh_options
                .as_ref()
                .unwrap()
                .passphrase
                .as_deref(),
            Some("stored-phrase")
        );
        assert_eq!(
            partial_resolved
                .sentinel_options
                .as_ref()
                .unwrap()
                .node_password
                .as_deref(),
            Some("stored-sentinel")
        );
        assert!(!backing
            .get_calls()
            .iter()
            .any(|(_, field)| *field == SecretField::SshPassword));
        assert_eq!(
            backing.get_calls(),
            vec![
                ("conn-1".into(), SecretField::RedisAuth),
                ("conn-1".into(), SecretField::SshPassphrase),
                ("conn-1".into(), SecretField::SentinelNodePassword),
            ]
        );

        // 3. 降级保存（savedSecrets 全为 false）的连接通过 transient 注入密码可正常解析，且不写盘
        let degraded_path = temp_store_path();
        save_connection(degraded_path.path(), &unavailable, draft(Some("degraded"))).unwrap();
        let before_file = std::fs::read_to_string(degraded_path.path()).unwrap();
        unavailable.reset_counts();
        let degraded_resolved = resolve_connection_config(
            degraded_path.path(),
            &unavailable,
            "degraded",
            None,
            Some(&full_transient),
        )
        .unwrap();
        assert_eq!(unavailable.total_calls(), 0);
        assert_eq!(degraded_resolved.auth.as_deref(), Some("temp-redis"));
        assert_eq!(
            std::fs::read_to_string(degraded_path.path()).unwrap(),
            before_file
        );
    }
}

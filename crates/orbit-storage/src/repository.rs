use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use orbit_core::ports::{NodeRepository, WorkspaceStore};
use orbit_domain::{
    AuthMethod, Credentials, ErrorCode, HostKeyState, Machine, MachineId, MachineProtocol,
    MachineStatus, OrbitError, ProxyJump, SecretString, SshOutboundProxyMode, WorkspaceLock,
    WorkspaceSettings, normalize_host, normalize_port, normalize_server_alive_count_max,
    normalize_server_alive_interval, normalize_tags, normalize_user,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Map, Value};

use crate::schema::now_ms;
use crate::vault::{SecretCodec, VaultEnvelope, VaultError};
use crate::{BackupInfo, ImportOptions, ImportReport, Storage, StorageError, WorkspaceSecurity};

const MACHINE_DOCUMENT_VERSION: i64 = 5;
const MAX_STATUS_ERROR_CHARS: usize = 300;

const MACHINE_COLUMNS: &str = "
    id, name, host, port, username, auth_type, group_id,
    is_top, position, updated_at_ms, document_json
";

#[derive(Clone)]
pub struct SqliteWorkspace {
    inner: Arc<WorkspaceInner>,
}

struct WorkspaceInner {
    storage: Mutex<Storage>,
    codec: SecretCodec,
    session_lock: Mutex<Option<WorkspaceLock>>,
}

impl SqliteWorkspace {
    pub fn open(path: impl AsRef<Path>, codec: SecretCodec) -> Result<Self, StorageError> {
        Ok(Self::from_storage(Storage::open(path)?, codec))
    }

    pub fn open_in_memory(codec: SecretCodec) -> Result<Self, StorageError> {
        Ok(Self::from_storage(Storage::open_in_memory()?, codec))
    }

    pub fn from_storage(storage: Storage, codec: SecretCodec) -> Self {
        Self {
            inner: Arc::new(WorkspaceInner {
                storage: Mutex::new(storage),
                codec,
                session_lock: Mutex::new(None),
            }),
        }
    }

    pub fn backup_to(&self, destination: impl AsRef<Path>) -> Result<BackupInfo, OrbitError> {
        let storage = self.storage()?;
        storage.backup_to(destination).map_err(map_storage_error)
    }

    pub fn import_legacy_file(
        &self,
        path: impl AsRef<Path>,
        options: ImportOptions,
    ) -> Result<ImportReport, OrbitError> {
        let report = {
            let mut storage = self.storage()?;
            storage
                .import_legacy_file(path, options)
                .map_err(map_storage_error)?
        };
        self.reset_session_lock()?;
        Ok(report)
    }

    pub fn import_legacy_json(
        &self,
        raw_json: &str,
        options: ImportOptions,
    ) -> Result<ImportReport, OrbitError> {
        let report = {
            let mut storage = self.storage()?;
            storage
                .import_legacy_json(raw_json, options)
                .map_err(map_storage_error)?
        };
        self.reset_session_lock()?;
        Ok(report)
    }

    pub fn import_legacy_bytes(
        &self,
        raw_bytes: &[u8],
        options: ImportOptions,
    ) -> Result<ImportReport, OrbitError> {
        let report = {
            let mut storage = self.storage()?;
            storage
                .import_legacy_bytes(raw_bytes, options)
                .map_err(map_storage_error)?
        };
        self.reset_session_lock()?;
        Ok(report)
    }

    pub fn lock_session(&self) -> Result<(), OrbitError> {
        self.set_session_lock(Some(WorkspaceLock::Locked))
    }

    pub fn unlock_session(&self) -> Result<(), OrbitError> {
        self.set_session_lock(Some(WorkspaceLock::Open))
    }

    pub fn reset_session_lock(&self) -> Result<(), OrbitError> {
        self.set_session_lock(None)
    }

    pub fn schema_lock_state(&self) -> Result<WorkspaceLock, OrbitError> {
        let storage = self.storage()?;
        schema_lock_state(&storage.conn)
    }

    pub fn security_sections(&self) -> Result<WorkspaceSecurity, OrbitError> {
        let storage = self.storage()?;
        storage.security_sections().map_err(map_storage_error)
    }

    pub fn set_security_sections(
        &self,
        password_hash: Option<&str>,
        vault: Option<&VaultEnvelope>,
    ) -> Result<(), OrbitError> {
        let mut storage = self.storage()?;
        storage
            .replace_security_sections(password_hash, vault)
            .map_err(map_storage_error)
    }

    fn set_session_lock(&self, lock: Option<WorkspaceLock>) -> Result<(), OrbitError> {
        let mut session = self.inner.session_lock.lock().map_err(|_| {
            internal_error("WORKSPACE_LOCK_POISONED", "session lock mutex poisoned")
        })?;
        *session = lock;
        Ok(())
    }

    fn storage(&self) -> Result<MutexGuard<'_, Storage>, OrbitError> {
        self.inner
            .storage
            .lock()
            .map_err(|_| internal_error("STORAGE_LOCK_POISONED", "storage mutex poisoned"))
    }

    pub(crate) fn note_storage(&self) -> Result<MutexGuard<'_, Storage>, OrbitError> {
        self.storage()
    }

    pub(crate) fn note_codec(&self) -> SecretCodec {
        self.inner.codec.clone()
    }

    pub(crate) fn require_workspace_access(&self) -> Result<(), OrbitError> {
        if self.current_lock_state()?.is_locked() {
            return Err(OrbitError::workspace_locked());
        }
        Ok(())
    }

    pub(crate) fn require_note_access(&self) -> Result<(), OrbitError> {
        self.require_workspace_access()
    }

    fn list_sync(&self) -> Result<Vec<Machine>, OrbitError> {
        let rows = {
            let storage = self.storage()?;
            let mut statement = storage
                .conn
                .prepare(&format!(
                    "SELECT {MACHINE_COLUMNS} FROM machines
                     ORDER BY is_top DESC, position ASC, id ASC"
                ))
                .map_err(sql_error)?;
            let mapped = statement
                .query_map([], map_machine_row)
                .map_err(sql_error)?;
            mapped.collect::<Result<Vec<_>, _>>().map_err(sql_error)?
        };
        rows.into_iter()
            .map(|row| decode_machine_row(row, &self.inner.codec))
            .collect()
    }

    fn get_sync(&self, id: &MachineId) -> Result<Option<Machine>, OrbitError> {
        let row = {
            let storage = self.storage()?;
            storage
                .conn
                .query_row(
                    &format!("SELECT {MACHINE_COLUMNS} FROM machines WHERE id = ?1"),
                    params![id.as_str()],
                    map_machine_row,
                )
                .optional()
                .map_err(sql_error)?
        };
        row.map(|row| decode_machine_row(row, &self.inner.codec))
            .transpose()
    }

    fn insert_sync(&self, machine: &Machine) -> Result<(), OrbitError> {
        let document_json = encode_machine_document_json(machine, &self.inner.codec)?;
        let updated_at = if machine.updated_at > 0 {
            machine.updated_at
        } else {
            now_ms()
        };
        let mut storage = self.storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM machines WHERE id = ?1",
                params![machine.id.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_error)?;
        if exists.is_some() {
            return Err(OrbitError::conflict(format!(
                "节点标识已存在: {}",
                machine.id
            )));
        }
        tx.execute(
            "INSERT INTO machines(
                id, name, host, port, username, auth_type, group_id,
                is_top, position, document_json, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                machine.id.as_str(),
                &machine.name,
                &machine.host,
                i64::from(machine.port),
                &machine.user,
                machine.auth_method.as_str(),
                &machine.group_id,
                i64::from(machine.is_top),
                machine.position,
                &document_json,
                updated_at,
            ],
        )
        .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(())
    }

    fn update_sync(&self, machine: &Machine) -> Result<bool, OrbitError> {
        let document_json = encode_machine_document_json(machine, &self.inner.codec)?;
        let updated_at = if machine.updated_at > 0 {
            machine.updated_at
        } else {
            now_ms()
        };
        let mut storage = self.storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let updated = tx
            .execute(
                "UPDATE machines SET
                    name = ?2,
                    host = ?3,
                    port = ?4,
                    username = ?5,
                    auth_type = ?6,
                    group_id = ?7,
                    is_top = ?8,
                    position = ?9,
                    document_json = ?10,
                    updated_at_ms = ?11
                 WHERE id = ?1",
                params![
                    machine.id.as_str(),
                    &machine.name,
                    &machine.host,
                    i64::from(machine.port),
                    &machine.user,
                    machine.auth_method.as_str(),
                    &machine.group_id,
                    i64::from(machine.is_top),
                    machine.position,
                    &document_json,
                    updated_at,
                ],
            )
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(updated == 1)
    }

    fn delete_sync(&self, id: &MachineId) -> Result<bool, OrbitError> {
        let mut storage = self.storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        let deleted = tx
            .execute("DELETE FROM machines WHERE id = ?1", params![id.as_str()])
            .map_err(sql_error)?;
        tx.commit().map_err(sql_error)?;
        Ok(deleted == 1)
    }

    fn current_lock_state(&self) -> Result<WorkspaceLock, OrbitError> {
        {
            let session = self.inner.session_lock.lock().map_err(|_| {
                internal_error("WORKSPACE_LOCK_POISONED", "session lock mutex poisoned")
            })?;
            if let Some(lock) = *session {
                return Ok(lock);
            }
        }
        self.schema_lock_state()
    }

    fn settings_sync(&self) -> Result<WorkspaceSettings, OrbitError> {
        let snapshot = {
            let storage = self.storage()?;
            storage.settings_snapshot().map_err(map_storage_error)?
        };
        if snapshot.is_empty() {
            return Ok(WorkspaceSettings::default());
        }
        serde_json::from_value(Value::Object(snapshot)).map_err(|error| {
            internal_error(
                "WORKSPACE_SETTINGS_INVALID",
                format!("stored workspace settings are invalid: {error}"),
            )
        })
    }

    fn save_settings_sync(&self, settings: &WorkspaceSettings) -> Result<(), OrbitError> {
        if settings.extra.contains_key("autoRefresh")
            || settings.extra.contains_key("autoRefreshConfigured")
        {
            return Err(OrbitError::invalid_argument(
                "settings.extra 不能覆盖 autoRefresh 字段",
            ));
        }
        let mut values = settings.extra.clone();
        values.insert("autoRefresh".to_owned(), Value::Bool(settings.auto_refresh));
        values.insert(
            "autoRefreshConfigured".to_owned(),
            Value::Bool(settings.auto_refresh_configured),
        );
        let encoded = values
            .into_iter()
            .map(|(key, value)| match serde_json::to_string(&value) {
                Ok(json) => Ok((key, json)),
                Err(error) => Err(internal_error(
                    "WORKSPACE_SETTINGS_ENCODE_FAILED",
                    format!("failed to encode setting '{key}': {error}"),
                )),
            })
            .collect::<Result<Vec<_>, _>>()?;

        let mut storage = self.storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        tx.execute("DELETE FROM settings", []).map_err(sql_error)?;
        let now = now_ms();
        {
            let mut statement = tx
                .prepare("INSERT INTO settings(key, value_json, updated_at_ms) VALUES (?1, ?2, ?3)")
                .map_err(sql_error)?;
            for (key, value_json) in encoded {
                statement
                    .execute(params![key, value_json, now])
                    .map_err(sql_error)?;
            }
        }
        tx.commit().map_err(sql_error)?;
        Ok(())
    }
}

#[async_trait]
impl NodeRepository for SqliteWorkspace {
    async fn list(&self) -> Result<Vec<Machine>, OrbitError> {
        self.list_sync()
    }

    async fn get(&self, id: &MachineId) -> Result<Option<Machine>, OrbitError> {
        self.get_sync(id)
    }

    async fn insert(&self, machine: Machine) -> Result<(), OrbitError> {
        self.insert_sync(&machine)
    }

    async fn update(&self, machine: Machine) -> Result<bool, OrbitError> {
        self.update_sync(&machine)
    }

    async fn delete(&self, id: &MachineId) -> Result<bool, OrbitError> {
        self.delete_sync(id)
    }
}

#[async_trait]
impl WorkspaceStore for SqliteWorkspace {
    async fn lock_state(&self) -> Result<WorkspaceLock, OrbitError> {
        self.current_lock_state()
    }

    async fn settings(&self) -> Result<WorkspaceSettings, OrbitError> {
        self.settings_sync()
    }

    async fn save_settings(&self, settings: WorkspaceSettings) -> Result<(), OrbitError> {
        self.save_settings_sync(&settings)
    }
}

struct MachineRow {
    id: String,
    name: String,
    host: String,
    port: i64,
    username: String,
    auth_type: String,
    group_id: String,
    is_top: i64,
    position: i64,
    updated_at_ms: i64,
    document_json: String,
}

fn map_machine_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MachineRow> {
    Ok(MachineRow {
        id: row.get(0)?,
        name: row.get(1)?,
        host: row.get(2)?,
        port: row.get(3)?,
        username: row.get(4)?,
        auth_type: row.get(5)?,
        group_id: row.get(6)?,
        is_top: row.get(7)?,
        position: row.get(8)?,
        updated_at_ms: row.get(9)?,
        document_json: row.get(10)?,
    })
}

fn encode_machine_document_json(
    machine: &Machine,
    codec: &SecretCodec,
) -> Result<String, OrbitError> {
    let mut document = Map::new();
    document.insert(
        "storageVersion".to_owned(),
        Value::from(MACHINE_DOCUMENT_VERSION),
    );
    document.insert("id".to_owned(), Value::String(machine.id.to_string()));
    document.insert("name".to_owned(), Value::String(machine.name.clone()));
    document.insert("host".to_owned(), Value::String(machine.host.clone()));
    document.insert("port".to_owned(), Value::from(machine.port));
    document.insert(
        "protocol".to_owned(),
        Value::String(machine.protocol.as_str().to_owned()),
    );
    document.insert("user".to_owned(), Value::String(machine.user.clone()));
    document.insert(
        "authType".to_owned(),
        Value::String(machine.auth_method.as_str().to_owned()),
    );
    if !matches!(machine.auth_method, AuthMethod::Agent)
        && !machine.credentials.auth_value.is_empty()
    {
        document.insert(
            "authValueEnc".to_owned(),
            Value::String(
                codec
                    .encrypt(machine.credentials.auth_value.expose())
                    .map_err(map_vault_error)?,
            ),
        );
    }
    if machine.auth_method == AuthMethod::Key && !machine.credentials.key_path.is_empty() {
        document.insert(
            "keyPath".to_owned(),
            Value::String(machine.credentials.key_path.clone()),
        );
    }
    if machine.auth_method == AuthMethod::Key && !machine.credentials.key_pass.is_empty() {
        document.insert(
            "keyPassEnc".to_owned(),
            Value::String(
                codec
                    .encrypt(machine.credentials.key_pass.expose())
                    .map_err(map_vault_error)?,
            ),
        );
    }
    if machine.auth_method == AuthMethod::Key && !machine.credentials.key_certificate.is_empty() {
        document.insert(
            "keyCertificateEnc".to_owned(),
            Value::String(
                codec
                    .encrypt(machine.credentials.key_certificate.expose())
                    .map_err(map_vault_error)?,
            ),
        );
    }
    if machine.auth_method == AuthMethod::KeyboardInteractive
        && !machine.credentials.totp_secret.is_empty()
    {
        document.insert(
            "totpSecretEnc".to_owned(),
            Value::String(
                codec
                    .encrypt(machine.credentials.totp_secret.expose())
                    .map_err(map_vault_error)?,
            ),
        );
    }
    if !machine.credentials.sudo_password.is_empty() {
        document.insert(
            "sudoPasswordEnc".to_owned(),
            Value::String(
                codec
                    .encrypt(machine.credentials.sudo_password.expose())
                    .map_err(map_vault_error)?,
            ),
        );
    }
    document.insert(
        "proxyJump".to_owned(),
        Value::String(machine.proxy_jump.as_str().to_owned()),
    );
    if machine.protocol == MachineProtocol::Ssh {
        document.insert(
            "hostKeyFingerprint".to_owned(),
            Value::String(machine.host_key.fingerprint.clone()),
        );
        document.insert(
            "hostKeyAlgorithm".to_owned(),
            Value::String(machine.host_key.algorithm.clone()),
        );
        document.insert(
            "hostKeyVerifiedAt".to_owned(),
            Value::from(machine.host_key.verified_at),
        );
    } else {
        document.insert(
            "hostKeyFingerprint".to_owned(),
            Value::String(String::new()),
        );
        document.insert("hostKeyAlgorithm".to_owned(), Value::String(String::new()));
        document.insert("hostKeyVerifiedAt".to_owned(), Value::from(0));
    }
    document.insert(
        "statusState".to_owned(),
        Value::String(status_wire_name(machine.status).to_owned()),
    );
    document.insert(
        "lastCheckedAt".to_owned(),
        machine
            .last_checked_at
            .map(Value::from)
            .unwrap_or(Value::Null),
    );
    document.insert(
        "latencyMs".to_owned(),
        machine.latency_ms.map(Value::from).unwrap_or(Value::Null),
    );
    document.insert(
        "refreshError".to_owned(),
        Value::String(machine.refresh_error.clone()),
    );
    document.insert(
        "groupId".to_owned(),
        Value::String(machine.group_id.clone()),
    );
    document.insert("remark".to_owned(), Value::String(machine.remark.clone()));
    document.insert("isTop".to_owned(), Value::Bool(machine.is_top));
    document.insert("position".to_owned(), Value::from(machine.position));
    document.insert(
        "tags".to_owned(),
        Value::Array(machine.tags.iter().cloned().map(Value::String).collect()),
    );
    document.insert(
        "serverAliveInterval".to_owned(),
        Value::from(machine.server_alive_interval),
    );
    document.insert(
        "serverAliveCountMax".to_owned(),
        Value::from(machine.server_alive_count_max),
    );
    document.insert(
        "identitiesOnly".to_owned(),
        Value::Bool(machine.identities_only),
    );
    document.insert("createdAt".to_owned(), Value::from(machine.created_at));
    document.insert("updatedAt".to_owned(), Value::from(machine.updated_at));
    document.insert(
        "loginShell".to_owned(),
        Value::String(machine.login_shell.clone()),
    );
    document.insert(
        "outboundProxyMode".to_owned(),
        Value::String(machine.outbound_proxy_mode.as_str().to_owned()),
    );
    document.insert(
        "outboundProxyHost".to_owned(),
        Value::String(machine.outbound_proxy_host.clone()),
    );
    document.insert(
        "outboundProxyPort".to_owned(),
        Value::from(machine.outbound_proxy_port),
    );
    document.insert(
        "outboundProxyUsername".to_owned(),
        Value::String(machine.outbound_proxy_username.clone()),
    );
    if !machine.credentials.proxy_password.is_empty() {
        document.insert(
            "outboundProxyPasswordEnc".to_owned(),
            Value::String(
                codec
                    .encrypt(machine.credentials.proxy_password.expose())
                    .map_err(map_vault_error)?,
            ),
        );
    }
    document.insert(
        "outboundProxyCommand".to_owned(),
        Value::String(machine.outbound_proxy_command.clone()),
    );
    document.insert(
        "identityAgent".to_owned(),
        Value::String(machine.identity_agent.clone()),
    );
    document.insert(
        "forwardAgent".to_owned(),
        Value::Bool(machine.forward_agent),
    );
    serde_json::to_string(&Value::Object(document)).map_err(|error| {
        internal_error(
            "MACHINE_DOCUMENT_ENCODE_FAILED",
            format!("failed to encode machine document: {error}"),
        )
    })
}

fn decode_machine_row(row: MachineRow, codec: &SecretCodec) -> Result<Machine, OrbitError> {
    let parsed: Value = serde_json::from_str(&row.document_json).map_err(|error| {
        internal_error(
            "MACHINE_DOCUMENT_INVALID_JSON",
            format!("machine '{}' document is not valid JSON: {error}", row.id),
        )
    })?;
    let object = parsed.as_object().ok_or_else(|| {
        internal_error(
            "MACHINE_DOCUMENT_INVALID",
            format!("machine '{}' document must be a JSON object", row.id),
        )
    })?;

    if let Some(version) = object.get("storageVersion") {
        let version = version.as_i64().ok_or_else(|| {
            internal_error(
                "MACHINE_DOCUMENT_UNSUPPORTED",
                format!("machine '{}' has a non-integer storageVersion", row.id),
            )
        })?;
        if !(1..=MACHINE_DOCUMENT_VERSION).contains(&version) {
            return Err(internal_error(
                "MACHINE_DOCUMENT_UNSUPPORTED",
                format!(
                    "machine '{}' uses unsupported storageVersion {version}",
                    row.id
                ),
            ));
        }
    }

    if let Some(value) = object.get("id") {
        let document_id = identifier_string(value).ok_or_else(|| {
            internal_error(
                "MACHINE_DOCUMENT_INVALID",
                format!("machine '{}' has an invalid document id", row.id),
            )
        })?;
        if document_id != row.id {
            return Err(internal_error(
                "MACHINE_DOCUMENT_INVALID",
                format!(
                    "machine row id '{}' does not match document id '{}'",
                    row.id, document_id
                ),
            ));
        }
    }

    let id = MachineId::parse(row.id.clone())
        .map_err(|error| corrupt_domain_error("MACHINE_ID_INVALID", error, &row.id))?;

    let name = scalar_string(object.get("name"))
        .map(|value| value.trim().to_owned())
        .unwrap_or(row.name);
    let host_raw = if object.contains_key("ip") {
        scalar_string(object.get("ip")).unwrap_or_default()
    } else {
        scalar_string(object.get("host")).unwrap_or_default()
    };
    let host_input = if host_raw.trim().is_empty() {
        row.host.as_str()
    } else {
        host_raw.trim()
    };
    let host = normalize_host(host_input)
        .map_err(|error| corrupt_domain_error("MACHINE_HOST_INVALID", error, &row.id))?;

    let port_input = match object.get("port") {
        None | Some(Value::Null) => u32::try_from(row.port).unwrap_or(0),
        Some(value) => parse_u32(value).ok_or_else(|| {
            internal_error(
                "MACHINE_PORT_INVALID",
                format!("machine '{}' has an invalid port", row.id),
            )
        })?,
    };
    let port = normalize_port(port_input)
        .map_err(|error| corrupt_domain_error("MACHINE_PORT_INVALID", error, &row.id))?;

    let user_raw = scalar_string(object.get("userName"))
        .or_else(|| scalar_string(object.get("user")))
        .unwrap_or_default();
    let user_input = if user_raw.trim().is_empty() {
        row.username.as_str()
    } else {
        user_raw.trim()
    };
    let user = normalize_user(user_input)
        .map_err(|error| corrupt_domain_error("MACHINE_USER_INVALID", error, &row.id))?;

    let protocol_raw = scalar_string(object.get("protocol"))
        .or_else(|| scalar_string(object.get("protocolType")))
        .unwrap_or_else(|| "ssh".to_owned());
    let protocol = MachineProtocol::parse(Some(&protocol_raw))
        .map_err(|error| corrupt_domain_error("MACHINE_PROTOCOL_INVALID", error, &row.id))?;

    let auth_raw = scalar_string(object.get("authType"))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| row.auth_type.clone());
    let auth_method = AuthMethod::parse(Some(&auth_raw))
        .map_err(|error| corrupt_domain_error("MACHINE_AUTH_INVALID", error, &row.id))?;
    if protocol != MachineProtocol::Ssh && auth_method != AuthMethod::Password {
        return Err(corrupt_domain_error(
            "MACHINE_AUTH_INVALID",
            OrbitError::invalid_argument("该主机协议仅支持密码认证"),
            &row.id,
        ));
    }

    let auth_value = match auth_method {
        AuthMethod::Agent => SecretString::default(),
        AuthMethod::Password | AuthMethod::Key | AuthMethod::KeyboardInteractive => {
            decode_secret_field(
                object,
                "authValueEnc",
                &["authValue", "password"],
                codec,
                &row.id,
            )?
        }
    };
    let key_path = match auth_method {
        AuthMethod::Key => scalar_string(object.get("keyPath"))
            .or_else(|| scalar_string(object.get("identityFile")))
            .unwrap_or_default()
            .trim()
            .to_owned(),
        AuthMethod::Password | AuthMethod::Agent | AuthMethod::KeyboardInteractive => String::new(),
    };
    let key_pass = match auth_method {
        AuthMethod::Key => decode_secret_field(
            object,
            "keyPassEnc",
            &["keyPass", "passphrase"],
            codec,
            &row.id,
        )?,
        AuthMethod::Password | AuthMethod::Agent | AuthMethod::KeyboardInteractive => {
            SecretString::default()
        }
    };
    let key_certificate = match auth_method {
        AuthMethod::Key => decode_secret_field(
            object,
            "keyCertificateEnc",
            &["keyCertificate"],
            codec,
            &row.id,
        )?,
        AuthMethod::Password | AuthMethod::Agent | AuthMethod::KeyboardInteractive => {
            SecretString::default()
        }
    };
    let totp_secret = match auth_method {
        AuthMethod::KeyboardInteractive => {
            decode_secret_field(object, "totpSecretEnc", &["totpSecret"], codec, &row.id)?
        }
        AuthMethod::Password | AuthMethod::Agent | AuthMethod::Key => SecretString::default(),
    };
    let sudo_password =
        decode_secret_field(object, "sudoPasswordEnc", &["sudoPassword"], codec, &row.id)?;
    let proxy_password = decode_secret_field(
        object,
        "outboundProxyPasswordEnc",
        &["outboundProxyPassword"],
        codec,
        &row.id,
    )?;

    let proxy_raw = scalar_string(object.get("proxyJump"))
        .or_else(|| scalar_string(object.get("jumpHost")))
        .unwrap_or_default();
    let proxy_jump = ProxyJump::parse(&proxy_raw)
        .map_err(|error| corrupt_domain_error("MACHINE_PROXY_INVALID", error, &row.id))?;

    let nested_host_key = object.get("hostKey").and_then(Value::as_object);
    let host_key = if protocol == MachineProtocol::Ssh {
        HostKeyState {
            fingerprint: scalar_string(object.get("hostKeyFingerprint"))
                .or_else(|| nested_string(nested_host_key, "fingerprint"))
                .unwrap_or_default()
                .trim()
                .to_owned(),
            algorithm: scalar_string(object.get("hostKeyAlgorithm"))
                .or_else(|| nested_string(nested_host_key, "algorithm"))
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase(),
            verified_at: parse_i64(object.get("hostKeyVerifiedAt"))
                .filter(|value| *value > 0)
                .unwrap_or(0),
        }
    } else {
        HostKeyState::default()
    };

    let last_checked_at = parse_i64(object.get("lastCheckedAt")).filter(|value| *value > 0);
    let explicit_status =
        scalar_string(object.get("statusState")).map(|value| value.trim().to_ascii_lowercase());
    let status = match explicit_status.as_deref() {
        Some("online") => MachineStatus::Online,
        Some("offline") => MachineStatus::Offline,
        Some("unchecked") => MachineStatus::Unchecked,
        _ if last_checked_at.is_some() => {
            if parse_bool(object.get("online")) == Some(true) {
                MachineStatus::Online
            } else {
                MachineStatus::Offline
            }
        }
        _ => MachineStatus::Unchecked,
    };
    let (last_checked_at, latency_ms, refresh_error) = match status {
        MachineStatus::Unchecked => (None, None, String::new()),
        MachineStatus::Online => (
            last_checked_at,
            parse_latency(object.get("latencyMs")),
            String::new(),
        ),
        MachineStatus::Offline => (
            last_checked_at,
            parse_latency(object.get("latencyMs")),
            scalar_string(object.get("refreshError"))
                .unwrap_or_default()
                .trim()
                .chars()
                .take(MAX_STATUS_ERROR_CHARS)
                .collect(),
        ),
    };

    let group_id = scalar_string(object.get("groupId")).unwrap_or(row.group_id);
    let remark = scalar_string(object.get("remark"))
        .or_else(|| scalar_string(object.get("desc")))
        .unwrap_or_default();
    let is_top = parse_bool(object.get("isTop"))
        .or_else(|| parse_bool(object.get("top")))
        .unwrap_or(row.is_top != 0);
    let position = parse_i64(object.get("position"))
        .or_else(|| parse_i64(object.get("sort")))
        .unwrap_or(row.position);
    let tags_value = object
        .get("tags")
        .or_else(|| object.get("labels"))
        .or_else(|| object.get("tag"));
    let tags = parse_catalog_tags(tags_value, &row.id)?;
    let server_alive_interval = match object
        .get("serverAliveInterval")
        .or_else(|| object.get("server_alive_interval"))
    {
        None | Some(Value::Null) => 0,
        Some(value) => {
            let seconds = parse_u32(value).ok_or_else(|| {
                internal_error(
                    "MACHINE_KEEPALIVE_INVALID",
                    format!("machine '{}' has an invalid ServerAliveInterval", row.id),
                )
            })?;
            normalize_server_alive_interval(seconds).map_err(|error| {
                corrupt_domain_error("MACHINE_KEEPALIVE_INVALID", error, &row.id)
            })?
        }
    };
    let server_alive_count_max = match object
        .get("serverAliveCountMax")
        .or_else(|| object.get("server_alive_count_max"))
    {
        None | Some(Value::Null) => 3,
        Some(value) => {
            let count = parse_u32(value).ok_or_else(|| {
                internal_error(
                    "MACHINE_KEEPALIVE_INVALID",
                    format!("machine '{}' has an invalid ServerAliveCountMax", row.id),
                )
            })?;
            normalize_server_alive_count_max(count).map_err(|error| {
                corrupt_domain_error("MACHINE_KEEPALIVE_INVALID", error, &row.id)
            })?
        }
    };
    let identities_only = parse_bool(object.get("identitiesOnly"))
        .or_else(|| parse_bool(object.get("identities_only")))
        .unwrap_or(false);
    let created_at = parse_i64(object.get("createdAt"))
        .filter(|value| *value > 0)
        .unwrap_or(row.updated_at_ms);
    let updated_at = parse_i64(object.get("updatedAt"))
        .filter(|value| *value > 0)
        .unwrap_or(row.updated_at_ms);
    let login_shell = scalar_string(object.get("loginShell"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let outbound_proxy_mode =
        SshOutboundProxyMode::parse(scalar_string(object.get("outboundProxyMode")).as_deref())
            .map_err(|error| corrupt_domain_error("MACHINE_PROXY_INVALID", error, &row.id))?;
    let outbound_proxy_host = scalar_string(object.get("outboundProxyHost"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let outbound_proxy_port = match object.get("outboundProxyPort") {
        None | Some(Value::Null) => 0,
        Some(value) => {
            let port = parse_u32(value).ok_or_else(|| {
                internal_error(
                    "MACHINE_PROXY_INVALID",
                    format!("machine '{}' has an invalid outbound proxy port", row.id),
                )
            })?;
            if port > u32::from(u16::MAX) {
                return Err(internal_error(
                    "MACHINE_PROXY_INVALID",
                    format!("machine '{}' outbound proxy port is out of range", row.id),
                ));
            }
            port as u16
        }
    };
    let outbound_proxy_username = scalar_string(object.get("outboundProxyUsername"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let outbound_proxy_command = scalar_string(object.get("outboundProxyCommand"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let identity_agent = scalar_string(object.get("identityAgent"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let forward_agent = parse_bool(object.get("forwardAgent")).unwrap_or(false);

    Ok(Machine {
        id,
        name,
        host,
        port,
        protocol,
        user,
        auth_method,
        credentials: Credentials {
            auth_value,
            key_path,
            key_pass,
            key_certificate,
            totp_secret,
            sudo_password,
            proxy_password,
        },
        proxy_jump,
        host_key,
        status,
        last_checked_at,
        latency_ms,
        refresh_error,
        group_id,
        remark,
        is_top,
        position,
        tags,
        server_alive_interval,
        server_alive_count_max,
        identities_only,
        created_at,
        updated_at,
        login_shell,
        outbound_proxy_mode,
        outbound_proxy_host,
        outbound_proxy_port,
        outbound_proxy_username,
        outbound_proxy_command,
        identity_agent,
        forward_agent,
    })
}

fn parse_catalog_tags(value: Option<&Value>, machine_id: &str) -> Result<Vec<String>, OrbitError> {
    let raw = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    internal_error(
                        "MACHINE_TAGS_INVALID",
                        format!("machine '{machine_id}' contains a non-string tag"),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(Value::String(value)) => value
            .split([',', ';'])
            .map(str::to_owned)
            .collect::<Vec<_>>(),
        Some(_) => {
            return Err(internal_error(
                "MACHINE_TAGS_INVALID",
                format!("machine '{machine_id}' tags must be an array or string"),
            ));
        }
    };
    normalize_tags(raw)
        .map_err(|error| corrupt_domain_error("MACHINE_TAGS_INVALID", error, machine_id))
}

fn decode_secret_field(
    object: &Map<String, Value>,
    encrypted_key: &str,
    plain_keys: &[&str],
    codec: &SecretCodec,
    machine_id: &str,
) -> Result<SecretString, OrbitError> {
    if let Some(value) = object.get(encrypted_key) {
        if value.is_null() {
            return Ok(SecretString::default());
        }
        let encoded = value.as_str().ok_or_else(|| {
            internal_error(
                "MACHINE_SECRET_FIELD_INVALID",
                format!("machine '{machine_id}' field '{encrypted_key}' must be a string"),
            )
        })?;
        if encoded.is_empty() {
            return Ok(SecretString::default());
        }
        return codec
            .decrypt(encoded)
            .map(SecretString::from)
            .map_err(map_vault_error);
    }

    for key in plain_keys {
        if let Some(value) = object.get(*key) {
            if value.is_null() {
                continue;
            }
            let plaintext = scalar_string(Some(value)).ok_or_else(|| {
                internal_error(
                    "MACHINE_SECRET_FIELD_INVALID",
                    format!("machine '{machine_id}' field '{key}' must be a string"),
                )
            })?;
            return Ok(SecretString::from(plaintext));
        }
    }
    Ok(SecretString::default())
}

fn schema_lock_state(connection: &rusqlite::Connection) -> Result<WorkspaceLock, OrbitError> {
    let mut statement = connection
        .prepare(
            "SELECT section, payload_json
             FROM workspace_sections
             WHERE section IN ('passwordHash', 'vault')
             ORDER BY section ASC",
        )
        .map_err(sql_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(sql_error)?;
    for row in rows {
        let (section, payload_json) = row.map_err(sql_error)?;
        if protected_section_has_value(&section, &payload_json) {
            return Ok(WorkspaceLock::Locked);
        }
    }
    Ok(WorkspaceLock::Open)
}

fn protected_section_has_value(section: &str, payload_json: &str) -> bool {
    let parsed = serde_json::from_str::<Value>(payload_json);
    match parsed {
        Ok(Value::Null) => false,
        Ok(Value::String(value)) => {
            if section == "passwordHash" {
                !value.trim().is_empty()
            } else {
                !value.is_empty()
            }
        }
        Ok(Value::Object(value)) => !value.is_empty(),
        Ok(Value::Bool(value)) => value,
        Ok(Value::Number(value)) => value.as_i64().is_none_or(|number| number != 0),
        Ok(Value::Array(value)) => !value.is_empty(),
        Err(_) => true,
    }
}

fn status_wire_name(status: MachineStatus) -> &'static str {
    match status {
        MachineStatus::Unchecked => "unchecked",
        MachineStatus::Online => "online",
        MachineStatus::Offline => "offline",
    }
}

fn identifier_string(value: &Value) -> Option<String> {
    match value {
        Value::String(value) if !value.trim().is_empty() => Some(value.trim().to_owned()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn scalar_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn nested_string(object: Option<&Map<String, Value>>, key: &str) -> Option<String> {
    scalar_string(object.and_then(|object| object.get(key)))
}

fn parse_u32(value: &Value) -> Option<u32> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .or_else(|| {
                number
                    .as_i64()
                    .filter(|value| *value >= 0)
                    .and_then(|value| u32::try_from(value).ok())
            }),
        Value::String(value) => value.trim().parse::<u32>().ok(),
        _ => None,
    }
}

fn parse_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|value| value.is_finite() && value.fract() == 0.0)
                .and_then(|value| i64::try_from(value as i128).ok())
        }),
        Value::String(value) => value.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn parse_latency(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(number) => number.as_u64().or_else(|| {
            number
                .as_f64()
                .filter(|value| value.is_finite() && *value >= 0.0)
                .map(|value| value.round())
                .filter(|value| *value <= u64::MAX as f64)
                .map(|value| value as u64)
        }),
        Value::String(value) => {
            let trimmed = value.trim();
            trimmed.parse::<u64>().ok().or_else(|| {
                trimmed
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && *value >= 0.0)
                    .map(|value| value.round())
                    .filter(|value| *value <= u64::MAX as f64)
                    .map(|value| value as u64)
            })
        }
        _ => None,
    }
}

fn parse_bool(value: Option<&Value>) -> Option<bool> {
    match value? {
        Value::Bool(value) => Some(*value),
        Value::Number(value) => value.as_i64().map(|value| value != 0),
        Value::String(value) => match value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn map_storage_error(error: StorageError) -> OrbitError {
    match error {
        StorageError::Vault(error) => map_vault_error(error),
        StorageError::Json(error) => internal_error(
            "STORAGE_JSON",
            format!("stored JSON could not be decoded: {error}"),
        ),
        error => OrbitError::new(
            ErrorCode::Internal,
            format!("{}: {error}", error.code()),
            true,
        ),
    }
}

fn map_vault_error(error: VaultError) -> OrbitError {
    internal_error(error.code(), error.to_string())
}

fn sql_error(error: rusqlite::Error) -> OrbitError {
    map_storage_error(error.into())
}

fn corrupt_domain_error(code: &'static str, error: OrbitError, machine_id: &str) -> OrbitError {
    internal_error(code, format!("machine '{machine_id}': {}", error.message))
}

fn internal_error(code: &'static str, message: impl AsRef<str>) -> OrbitError {
    OrbitError::new(
        ErrorCode::Internal,
        format!("{code}: {}", message.as_ref()),
        false,
    )
}

#[cfg(test)]
mod catalog_metadata_tests {
    use super::*;
    use crate::DataKey;

    #[test]
    fn machine_tags_and_keepalive_survive_sqlite_roundtrip() {
        let workspace =
            SqliteWorkspace::open_in_memory(SecretCodec::new(DataKey::generate().expect("key")))
                .expect("workspace");
        let machine = Machine::create(
            MachineId::parse("host-a").expect("id"),
            orbit_domain::MachineInput {
                name: Some("Web".to_owned()),
                host: Some("web.example.com".to_owned()),
                port: Some(22),
                user: Some("deploy".to_owned()),
                auth_method: Some("key".to_owned()),
                key_path: Some("~/.ssh/id_ed25519".to_owned()),
                tags: Some(vec!["prod".to_owned(), "web".to_owned(), "PROD".to_owned()]),
                server_alive_interval: Some(45),
                server_alive_count_max: Some(5),
                identities_only: Some(true),
                ..orbit_domain::MachineInput::default()
            },
            1,
        )
        .expect("machine");
        workspace.insert_sync(&machine).expect("insert");
        let stored = workspace
            .get_sync(&machine.id)
            .expect("query")
            .expect("machine");
        assert_eq!(stored.tags, vec!["prod".to_owned(), "web".to_owned()]);
        assert_eq!(stored.server_alive_interval, 45);
        assert_eq!(stored.server_alive_count_max, 5);
        assert!(stored.identities_only);
    }

    #[test]
    fn agent_and_keyboard_interactive_auth_survive_sqlite_roundtrip() {
        let workspace =
            SqliteWorkspace::open_in_memory(SecretCodec::new(DataKey::generate().expect("key")))
                .expect("workspace");
        let mut agent = Machine::create(
            MachineId::parse("agent-host").expect("id"),
            orbit_domain::MachineInput {
                name: Some("Agent".to_owned()),
                host: Some("agent.example.com".to_owned()),
                auth_method: Some("publickey_agent".to_owned()),
                auth_value: Some(SecretString::from("must-not-persist")),
                identities_only: Some(true),
                ..orbit_domain::MachineInput::default()
            },
            1,
        )
        .expect("agent machine");
        agent.credentials.auth_value = SecretString::from("must-not-persist");
        agent.credentials.key_path = "/tmp/ignored-agent-key".to_owned();
        agent.credentials.key_pass = SecretString::from("must-not-persist-pass");
        workspace.insert_sync(&agent).expect("insert agent");
        let stored_agent = workspace
            .get_sync(&agent.id)
            .expect("query agent")
            .expect("agent");
        assert_eq!(stored_agent.auth_method, AuthMethod::Agent);
        assert!(stored_agent.identities_only);
        assert!(stored_agent.credentials.auth_value.is_empty());
        assert!(stored_agent.credentials.key_path.is_empty());
        assert!(!stored_agent.credentials.has_credential());

        let interactive = Machine::create(
            MachineId::parse("mfa-host").expect("id"),
            orbit_domain::MachineInput {
                name: Some("MFA".to_owned()),
                host: Some("mfa.example.com".to_owned()),
                auth_method: Some("mfa".to_owned()),
                auth_value: Some(SecretString::from("fallback-password")),
                key_path: Some("/tmp/ignored-key".to_owned()),
                totp_secret: Some(SecretString::from("jbsw y3dp-ehpk 3pxp")),
                ..orbit_domain::MachineInput::default()
            },
            2,
        )
        .expect("mfa machine");
        workspace
            .insert_sync(&interactive)
            .expect("insert interactive");
        let stored_interactive = workspace
            .get_sync(&interactive.id)
            .expect("query interactive")
            .expect("interactive");
        assert_eq!(
            stored_interactive.auth_method,
            AuthMethod::KeyboardInteractive
        );
        assert_eq!(
            stored_interactive.credentials.auth_value.expose(),
            "fallback-password"
        );
        assert!(stored_interactive.credentials.key_path.is_empty());
        assert!(stored_interactive.credentials.key_pass.is_empty());
        assert_eq!(
            stored_interactive.credentials.totp_secret.expose(),
            "JBSWY3DPEHPK3PXP"
        );
        assert!(stored_interactive.public_view().has_totp_secret);
        assert!(stored_interactive.credentials.has_credential());
        let document_json: String = workspace
            .storage()
            .expect("storage")
            .conn
            .query_row(
                "SELECT document_json FROM machines WHERE id = ?1",
                params![interactive.id.as_str()],
                |row| row.get(0),
            )
            .expect("document");
        assert!(document_json.contains("totpSecretEnc"));
        assert!(!document_json.contains("JBSWY3DPEHPK3PXP"));
        assert!(!document_json.contains("fallback-password"));
    }

    #[test]
    fn legacy_tags_and_keepalive_defaults_decode_safely() {
        assert_eq!(
            parse_catalog_tags(Some(&Value::String("prod; web; PROD".to_owned())), "host-a")
                .expect("tags"),
            vec!["prod".to_owned(), "web".to_owned()]
        );
        assert_eq!(
            parse_catalog_tags(None, "host-a").expect("missing tags"),
            Vec::<String>::new()
        );
        assert!(parse_catalog_tags(Some(&Value::from(42)), "host-a").is_err());
    }

    #[test]
    fn non_ssh_protocol_documents_do_not_persist_host_keys() {
        let workspace =
            SqliteWorkspace::open_in_memory(SecretCodec::new(DataKey::generate().expect("key")))
                .expect("workspace");
        let mut ftp = Machine::create(
            MachineId::parse("ftp-host").expect("id"),
            orbit_domain::MachineInput {
                name: Some("FTP".to_owned()),
                host: Some("ftp.example.com".to_owned()),
                protocol: Some("ftp".to_owned()),
                user: Some("alice".to_owned()),
                auth_value: Some(SecretString::from("ftp-password")),
                ..orbit_domain::MachineInput::default()
            },
            1,
        )
        .expect("ftp machine");
        ftp.host_key = HostKeyState {
            fingerprint: "SHA256:stale-ssh-key".to_owned(),
            algorithm: "ssh-ed25519".to_owned(),
            verified_at: 10,
        };
        workspace.insert_sync(&ftp).expect("insert");

        let stored = workspace
            .get_sync(&ftp.id)
            .expect("query")
            .expect("stored machine");
        assert_eq!(stored.protocol, MachineProtocol::Ftp);
        assert!(stored.host_key.fingerprint.is_empty());
        assert!(stored.host_key.algorithm.is_empty());
        assert_eq!(stored.host_key.verified_at, 0);

        let document_json: String = workspace
            .storage()
            .expect("storage")
            .conn
            .query_row(
                "SELECT document_json FROM machines WHERE id = ?1",
                params![ftp.id.as_str()],
                |row| row.get(0),
            )
            .expect("document");
        let document: Value = serde_json::from_str(&document_json).expect("json");
        assert_eq!(document["storageVersion"], MACHINE_DOCUMENT_VERSION);
        assert_eq!(document["protocol"], "ftp");
        assert_eq!(document["hostKeyFingerprint"], "");
    }
}

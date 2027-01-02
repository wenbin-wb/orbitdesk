use std::fmt;
use std::fs;
use std::fs::OpenOptions;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use futures::executor::block_on;
use orbit_ai::{
    AiClient, AiError, AiProviderConfig, ChatMessage, ChatOptions, ChatResponse, ChatSession,
    ConnectionTest, CustomToolRegistry, KnowledgeBase, StreamEvent, ToolAuditLog,
};
use orbit_core::ports::{NodeRepository, WorkspaceStore};
use orbit_core::{NodeService, NodeUpdate};
use orbit_domain::{
    Machine, MachineId, MachineInput, MachineProtocol, MachineStatus, MachineStatusReport,
    PublicMachine, WorkspaceSettings,
};
use orbit_platform::browser_manager::{BrowserInfo, BrowserManager, BrowserOpenResult};
use orbit_storage::vault::{
    hash_password_scrypt, read_key_file, remove_key_file, verify_password_hash,
    write_key_file_atomic,
};
use orbit_storage::{
    DataKey, ImportOptions, SecretCodec, SqliteWorkspace, VaultEnvelope, VaultError,
    WorkspaceSecurity, validate_database,
};
use orbit_sync::{
    MAX_BACKUP_BYTES, MAX_NATIVE_DATABASE_BYTES, MAX_NATIVE_KNOWN_HOSTS_BYTES, NativeBackupData,
    decrypt_native_backup, encrypt_native_backup,
};
use orbit_transport::{
    DirectTcpIpConnector, HostKeyProbe, SshConfig, SshConnection, SshTimeouts, TelnetClient,
    TelnetConfig, probe_host_key, remove_known_host_keys, upsert_known_host_line,
};
use serde_json::{Map, Value, json};
use tokio::sync::{OnceCell, mpsc};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize as _;

use crate::browser::{
    browser_runtime, build_browser_manager, build_ssh_config_resolved,
    build_terminal_ssh_config_resolved, validate_proxy_jump_chain,
};
use crate::error::RuntimeError;
use crate::file_tools::{
    ArchiveCompressRequest, ArchiveExtractRequest, BatchRenamePlan, BatchRenameRule,
    RemoteDownloadOutcome, RemoteDownloadRequest, RemoteSearchEntry, RemoteSearchQuery,
    build_archive_compress_command, build_archive_extract_command, build_archive_list_command,
    build_remote_download_command, build_remote_search_command,
    compress_remote_archive_with_config as compress_archive_impl,
    download_remote_url_with_config as download_url_impl,
    execute_batch_rename_with_config as execute_rename_impl, export_search_csv, export_search_json,
    extract_remote_archive_with_config as extract_archive_impl,
    inspect_remote_archive_with_config as inspect_archive_impl,
    plan_batch_rename as plan_rename_impl, search_remote_files_with_config as search_files_impl,
};
use crate::forward::{
    LocalProxyInfo, PortForwardInfo, PortForwardManager, RemotePortForwardInfo, RemoteSocksInfo,
};
use crate::ftp::{
    FtpConnectionTest, FtpDirectoryListing, FtpDownloadedFile, FtpLocalWritePolicy, FtpRemoval,
    FtpRuntimeConfig, FtpSecurity, FtpUploadedFile, ftp_download_file as ftp_download_file_impl,
    ftp_list_directory as ftp_list_directory_impl, ftp_make_directory as ftp_make_directory_impl,
    ftp_remove_entry as ftp_remove_entry_impl, ftp_rename_entry as ftp_rename_entry_impl,
    ftp_test_connection as ftp_test_connection_impl, ftp_upload_file as ftp_upload_file_impl,
};
use crate::inspect::{Inspection, inspect_workspace, security_is_empty};
use crate::mcp::{McpRuntimeContext, McpService};
use crate::remote_desktop::RemoteDesktopRegistry;
use crate::sftp::{
    DownloadedDirectory, DownloadedFile, FileRevision, HexPreview, LineEnding, SftpDirectory,
    TextEncoding, TextFile, UploadedFile, copy_entry_with_config, create_directory_with_config,
    delete_entry_with_config, download_directory_with_config, download_file_with_config,
    list_directory_with_config, read_hex_preview_with_config, read_text_file_with_config,
    rename_entry_with_config, sanitize_download_name, save_text_file_with_config,
    set_permissions_with_config, upload_file_with_config,
};
use crate::system::{
    ComposeSnapshotDiff, ComposeSnapshotReason, ComposeSnapshotSummary, SystemInventory,
    SystemOperation, capture_compose_snapshot_with_config, collect_inventory_with_config,
    diff_compose_snapshot_with_current_with_config, restore_compose_snapshot_with_config,
    run_operation_with_config,
};
use crate::telnet::{TelnetRuntimeConfig, TelnetSession, start_telnet_session};
use crate::terminal::{TerminalSession, start_terminal_session_with_auth};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePaths {
    pub data_dir: PathBuf,
    pub database: PathBuf,
    pub legacy_json: PathBuf,
    pub key_file: PathBuf,
}

const FILE_NAVIGATION_KEY: &str = "nativeFileNavigation";
const AI_PROVIDERS_SETTING_KEY: &str = "ai.providers";
const AI_SESSIONS_SETTING_KEY: &str = "ai.sessionsEnc";
const AI_KNOWLEDGE_SETTING_KEY: &str = "ai.knowledgeEnc.v1";
const AI_CUSTOM_TOOLS_SETTING_KEY: &str = "ai.customToolsEnc.v1";
const AI_TOOL_AUDIT_SETTING_KEY: &str = "ai.toolAuditEnc.v1";
const AI_SESSIONS_VERSION: u32 = 1;
const MAX_FILE_BOOKMARKS: usize = 32;
const MAX_RECENT_DIRECTORIES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileNavigationState {
    pub bookmarks: Vec<String>,
    pub recent: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSearchExportFormat {
    Json,
    Csv,
}

impl FileSearchExportFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeBackupExport {
    pub path: PathBuf,
    pub bytes: u64,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeBackupRestore {
    pub status: RuntimeStatus,
    pub recovery_path: PathBuf,
}

impl RuntimePaths {
    pub fn for_data_dir(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        Self {
            database: data_dir.join("orbit-native.sqlite3"),
            legacy_json: data_dir.join("orbit-data.json"),
            key_file: data_dir.join("orbit-secret.key"),
            data_dir,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeStatus {
    Locked { has_password: bool, has_vault: bool },
    Open { has_password: bool },
}

impl RuntimeStatus {
    pub const fn is_locked(self) -> bool {
        matches!(self, Self::Locked { .. })
    }

    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open { .. })
    }

    pub const fn has_password(self) -> bool {
        match self {
            Self::Locked { has_password, .. } | Self::Open { has_password } => has_password,
        }
    }

    fn from_security(security: &WorkspaceSecurity) -> Self {
        if security.vault.is_some() || security.password_hash.is_some() {
            Self::Locked {
                has_password: true,
                has_vault: security.vault.is_some(),
            }
        } else {
            Self::Open {
                has_password: false,
            }
        }
    }
}

#[derive(Clone)]
pub struct NativeRuntime {
    paths: RuntimePaths,
    state: Arc<Mutex<RuntimeState>>,
    navigation_write: Arc<tokio::sync::Mutex<()>>,
    lifecycle: Arc<Mutex<()>>,
    remote_desktops: Arc<RemoteDesktopRegistry>,
    mcp: Arc<McpService>,
}

impl fmt::Debug for NativeRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeRuntime")
            .field("paths", &self.paths)
            .finish_non_exhaustive()
    }
}

enum RuntimeState {
    Locked(RuntimeStatus),
    Open(OpenState),
}

struct OpenState {
    service: Arc<NodeService>,
    repository: Arc<SqliteWorkspace>,
    browser: Arc<OnceCell<BrowserManager>>,
    port_forwards: Arc<PortForwardManager>,
    codec: SecretCodec,
    status: RuntimeStatus,
}

struct OpenedWorkspace {
    workspace: Arc<SqliteWorkspace>,
    service: Arc<NodeService>,
}

struct BrowserParts {
    repository: Arc<dyn NodeRepository>,
    browser: Arc<OnceCell<BrowserManager>>,
    data_directory: PathBuf,
}

impl NativeRuntime {
    pub fn open(paths: RuntimePaths) -> Result<Self, RuntimeError> {
        let inspection = inspect_workspace(&paths)?;
        let status = RuntimeStatus::from_security(&inspection.security);
        let state = if status.is_locked() {
            RuntimeState::Locked(status)
        } else {
            RuntimeState::Open(open_unprotected(&paths, &inspection)?)
        };
        Ok(Self {
            paths,
            state: Arc::new(Mutex::new(state)),
            navigation_write: Arc::new(tokio::sync::Mutex::new(())),
            lifecycle: Arc::new(Mutex::new(())),
            remote_desktops: Arc::new(RemoteDesktopRegistry::default()),
            mcp: Arc::new(McpService::new()),
        })
    }

    pub fn paths(&self) -> &RuntimePaths {
        &self.paths
    }

    pub fn status(&self) -> Result<RuntimeStatus, RuntimeError> {
        Ok(self.state()?.status())
    }

    pub fn unlock(&self, password: &str) -> Result<RuntimeStatus, RuntimeError> {
        let _lifecycle = self
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let RuntimeState::Open(open) = &*self.state()? {
            return Ok(open.status);
        }

        let inspection = inspect_workspace(&self.paths)?;
        let opened = if security_is_empty(&inspection.security) {
            open_unprotected(&self.paths, &inspection)?
        } else {
            unlock_protected(&self.paths, &inspection, password)?
        };
        let status = opened.status;
        *self.state()? = RuntimeState::Open(opened);
        Ok(status)
    }

    pub fn lock(&self) -> Result<RuntimeStatus, RuntimeError> {
        let _lifecycle = self
            .lifecycle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (browser, forwards) = {
            let state = self.state()?;
            match &*state {
                RuntimeState::Open(open) if !open.status.has_password() => {
                    return Ok(open.status);
                }
                RuntimeState::Open(open) => (
                    open.browser.get().cloned(),
                    Some(Arc::clone(&open.port_forwards)),
                ),
                RuntimeState::Locked(_) => (None, None),
            }
        };
        self.mcp_persist_audit_before_lock();
        self.mcp_service().cancel_for_lock();
        self.remote_desktops.close_all();
        if let Some(manager) = browser {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    manager.close_all().await;
                });
            } else if let Ok(runtime) = browser_runtime() {
                let _ = runtime.block_on(manager.close_all());
            }
        }
        if let Some(manager) = forwards {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    manager.close_all().await;
                });
            } else if let Ok(runtime) = browser_runtime() {
                runtime.block_on(manager.close_all());
            }
        }
        let inspection = inspect_workspace(&self.paths)?;
        let status = RuntimeStatus::from_security(&inspection.security);
        if status.is_locked() {
            *self.state()? = RuntimeState::Locked(status);
        }
        Ok(status)
    }

    pub async fn list_nodes(&self) -> Result<Vec<PublicMachine>, RuntimeError> {
        Ok(self.service()?.list().await?)
    }

    pub async fn get_node(&self, id: &str) -> Result<PublicMachine, RuntimeError> {
        let id = MachineId::parse(id)?;
        Ok(self.service()?.get(&id).await?)
    }

    pub async fn create_node(&self, input: MachineInput) -> Result<PublicMachine, RuntimeError> {
        Ok(self.service()?.create(input, now_ms()).await?)
    }

    pub async fn update_node(
        &self,
        id: &str,
        input: MachineInput,
    ) -> Result<NodeUpdate, RuntimeError> {
        let id = MachineId::parse(id)?;
        Ok(self.service()?.update(&id, input, now_ms()).await?)
    }

    pub async fn delete_node(&self, id: &str) -> Result<bool, RuntimeError> {
        let id = MachineId::parse(id)?;
        Ok(self.service()?.delete(std::slice::from_ref(&id)).await? == 1)
    }

    pub async fn record_status(
        &self,
        id: &str,
        report: MachineStatusReport,
    ) -> Result<PublicMachine, RuntimeError> {
        let id = MachineId::parse(id)?;
        Ok(self.service()?.record_status(&id, report, now_ms()).await?)
    }

    pub async fn settings(&self) -> Result<WorkspaceSettings, RuntimeError> {
        Ok(self.service()?.settings().await?)
    }

    pub async fn save_settings(
        &self,
        settings: WorkspaceSettings,
    ) -> Result<WorkspaceSettings, RuntimeError> {
        Ok(self.service()?.save_settings(settings).await?)
    }

    /// Serialized read-modify-write for workspace settings shared with file
    /// navigation persistence, so UI preferences and navigation state never
    /// overwrite each other.
    pub async fn update_settings(
        &self,
        update: impl FnOnce(&mut WorkspaceSettings) + Send,
    ) -> Result<WorkspaceSettings, RuntimeError> {
        let _guard = self.navigation_write.lock().await;
        let mut settings = self.settings().await?;
        update(&mut settings);
        self.save_settings(settings).await
    }

    pub fn update_settings_blocking(
        &self,
        update: impl FnOnce(&mut WorkspaceSettings) + Send,
    ) -> Result<WorkspaceSettings, RuntimeError> {
        block_on(self.update_settings(update))
    }

    pub fn list_nodes_blocking(&self) -> Result<Vec<PublicMachine>, RuntimeError> {
        block_on(self.list_nodes())
    }

    pub fn get_node_blocking(&self, id: &str) -> Result<PublicMachine, RuntimeError> {
        block_on(self.get_node(id))
    }

    pub fn create_node_blocking(&self, input: MachineInput) -> Result<PublicMachine, RuntimeError> {
        block_on(self.create_node(input))
    }

    pub fn update_node_blocking(
        &self,
        id: &str,
        input: MachineInput,
    ) -> Result<NodeUpdate, RuntimeError> {
        block_on(self.update_node(id, input))
    }

    pub fn delete_node_blocking(&self, id: &str) -> Result<bool, RuntimeError> {
        block_on(self.delete_node(id))
    }

    pub fn record_status_blocking(
        &self,
        id: &str,
        report: MachineStatusReport,
    ) -> Result<PublicMachine, RuntimeError> {
        block_on(self.record_status(id, report))
    }

    pub fn settings_blocking(&self) -> Result<WorkspaceSettings, RuntimeError> {
        block_on(self.settings())
    }

    pub fn save_settings_blocking(
        &self,
        settings: WorkspaceSettings,
    ) -> Result<WorkspaceSettings, RuntimeError> {
        block_on(self.save_settings(settings))
    }

    pub fn list_ai_providers_blocking(&self) -> Result<Vec<AiProviderConfig>, RuntimeError> {
        let codec = self.ai_codec()?;
        let settings = self.settings_blocking()?;
        decode_ai_providers(&settings, &codec)
    }

    pub fn save_ai_provider_blocking(
        &self,
        config: AiProviderConfig,
    ) -> Result<Vec<AiProviderConfig>, RuntimeError> {
        config
            .validate()
            .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))?;
        let codec = self.ai_codec()?;
        let encoded = encode_ai_provider(&config, &codec)?;
        let provider_id = config.id.clone();
        self.update_settings_blocking(move |settings| {
            let mut providers = settings
                .extra
                .get(AI_PROVIDERS_SETTING_KEY)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            providers.retain(|provider| {
                provider.get("id").and_then(Value::as_str) != Some(provider_id.as_str())
            });
            providers.push(encoded);
            settings
                .extra
                .insert(AI_PROVIDERS_SETTING_KEY.to_owned(), Value::Array(providers));
        })?;
        self.list_ai_providers_blocking()
    }

    pub fn delete_ai_provider_blocking(
        &self,
        provider_id: &str,
    ) -> Result<Vec<AiProviderConfig>, RuntimeError> {
        let provider_id = provider_id.trim().to_owned();
        if provider_id.is_empty() {
            return Err(RuntimeError::InvalidArgument(
                "AI provider id must not be empty".to_owned(),
            ));
        }
        self.update_settings_blocking(move |settings| {
            let mut providers = settings
                .extra
                .get(AI_PROVIDERS_SETTING_KEY)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            providers.retain(|provider| {
                provider.get("id").and_then(Value::as_str) != Some(provider_id.as_str())
            });
            if providers.is_empty() {
                settings.extra.remove(AI_PROVIDERS_SETTING_KEY);
            } else {
                settings
                    .extra
                    .insert(AI_PROVIDERS_SETTING_KEY.to_owned(), Value::Array(providers));
            }
        })?;
        self.list_ai_providers_blocking()
    }

    pub fn list_ai_sessions_blocking(&self) -> Result<Vec<ChatSession>, RuntimeError> {
        let codec = self.ai_codec()?;
        let settings = self.settings_blocking()?;
        decode_ai_sessions(&settings, &codec)
    }

    pub fn save_ai_sessions_blocking(
        &self,
        sessions: Vec<ChatSession>,
    ) -> Result<(), RuntimeError> {
        let codec = self.ai_codec()?;
        for session in &sessions {
            session
                .validate()
                .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))?;
        }
        let payload = json!({
            "version": AI_SESSIONS_VERSION,
            "sessions": sessions,
        });
        let encoded = codec
            .encrypt(&payload.to_string())
            .map_err(RuntimeError::from)?;
        let empty = sessions.is_empty();
        self.update_settings_blocking(move |settings| {
            if empty {
                settings.extra.remove(AI_SESSIONS_SETTING_KEY);
            } else {
                settings.extra.insert(
                    AI_SESSIONS_SETTING_KEY.to_owned(),
                    Value::String(encoded.clone()),
                );
            }
        })?;
        Ok(())
    }

    pub fn load_ai_knowledge_blocking(&self) -> Result<KnowledgeBase, RuntimeError> {
        self.read_ai_encrypted_setting_blocking(AI_KNOWLEDGE_SETTING_KEY)?
            .map_or_else(
                || Ok(KnowledgeBase::new()),
                |plaintext| KnowledgeBase::from_json(&plaintext).map_err(map_ai_error),
            )
    }

    pub fn save_ai_knowledge_blocking(
        &self,
        knowledge: &KnowledgeBase,
    ) -> Result<(), RuntimeError> {
        let payload = knowledge.to_json().map_err(map_ai_error)?;
        self.write_ai_encrypted_setting_blocking(
            AI_KNOWLEDGE_SETTING_KEY,
            payload,
            knowledge.is_empty(),
        )
    }

    pub fn load_ai_custom_tools_blocking(&self) -> Result<CustomToolRegistry, RuntimeError> {
        self.read_ai_encrypted_setting_blocking(AI_CUSTOM_TOOLS_SETTING_KEY)?
            .map_or_else(
                || Ok(CustomToolRegistry::new()),
                |plaintext| CustomToolRegistry::from_json(&plaintext).map_err(map_ai_error),
            )
    }

    pub fn save_ai_custom_tools_blocking(
        &self,
        registry: &CustomToolRegistry,
    ) -> Result<(), RuntimeError> {
        let payload = registry.to_json().map_err(map_ai_error)?;
        self.write_ai_encrypted_setting_blocking(
            AI_CUSTOM_TOOLS_SETTING_KEY,
            payload,
            registry.is_empty(),
        )
    }

    pub fn load_ai_tool_audit_blocking(&self) -> Result<ToolAuditLog, RuntimeError> {
        self.read_ai_encrypted_setting_blocking(AI_TOOL_AUDIT_SETTING_KEY)?
            .map_or_else(
                || Ok(ToolAuditLog::new()),
                |plaintext| ToolAuditLog::from_json(&plaintext).map_err(map_ai_error),
            )
    }

    pub fn save_ai_tool_audit_blocking(&self, audit: &ToolAuditLog) -> Result<(), RuntimeError> {
        let payload = audit.to_json().map_err(map_ai_error)?;
        self.write_ai_encrypted_setting_blocking(
            AI_TOOL_AUDIT_SETTING_KEY,
            payload,
            audit.is_empty(),
        )
    }

    fn read_ai_encrypted_setting_blocking(
        &self,
        key: &str,
    ) -> Result<Option<String>, RuntimeError> {
        let codec = self.ai_codec()?;
        let settings = self.settings_blocking()?;
        let Some(value) = settings.extra.get(key) else {
            return Ok(None);
        };
        let encoded = value.as_str().ok_or_else(|| {
            RuntimeError::InvalidArgument(format!("{key} must be an encrypted string"))
        })?;
        codec.decrypt(encoded).map(Some).map_err(RuntimeError::from)
    }

    fn write_ai_encrypted_setting_blocking(
        &self,
        key: &'static str,
        plaintext: String,
        empty: bool,
    ) -> Result<(), RuntimeError> {
        let encoded = if empty {
            None
        } else {
            let codec = self.ai_codec()?;
            Some(codec.encrypt(&plaintext).map_err(RuntimeError::from)?)
        };
        self.update_settings_blocking(move |settings| {
            if let Some(encoded) = encoded {
                settings
                    .extra
                    .insert(key.to_owned(), Value::String(encoded));
            } else {
                settings.extra.remove(key);
            }
        })?;
        Ok(())
    }

    pub(crate) fn ai_codec(&self) -> Result<SecretCodec, RuntimeError> {
        match &*self.state()? {
            RuntimeState::Locked(_) => Err(RuntimeError::Locked),
            RuntimeState::Open(open) => Ok(open.codec.clone()),
        }
    }

    pub fn test_ai_provider_blocking(
        &self,
        config: AiProviderConfig,
    ) -> Result<ConnectionTest, RuntimeError> {
        let client = AiClient::new(config).map_err(map_ai_error)?;
        browser_runtime()?
            .block_on(client.test_connection())
            .map_err(map_ai_error)
    }

    pub fn complete_ai_chat_blocking(
        &self,
        config: AiProviderConfig,
        messages: Vec<ChatMessage>,
        options: ChatOptions,
    ) -> Result<ChatResponse, RuntimeError> {
        let client = AiClient::new(config).map_err(map_ai_error)?;
        browser_runtime()?
            .block_on(client.complete_chat(&messages, &options))
            .map_err(map_ai_error)
    }

    pub fn stream_ai_chat_blocking(
        &self,
        config: AiProviderConfig,
        messages: Vec<ChatMessage>,
        options: ChatOptions,
        cancel: CancellationToken,
    ) -> Result<mpsc::Receiver<Result<StreamEvent, AiError>>, RuntimeError> {
        let client = AiClient::new(config).map_err(map_ai_error)?;
        browser_runtime()?
            .block_on(client.stream_chat(&messages, &options, cancel))
            .map_err(map_ai_error)
    }

    pub async fn file_navigation(
        &self,
        machine_id: &str,
    ) -> Result<FileNavigationState, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let settings = self.settings().await?;
        Ok(read_file_navigation(&settings, machine.id.as_str()))
    }

    pub fn file_navigation_blocking(
        &self,
        machine_id: &str,
    ) -> Result<FileNavigationState, RuntimeError> {
        block_on(self.file_navigation(machine_id))
    }

    pub async fn save_file_navigation(
        &self,
        machine_id: &str,
        state: FileNavigationState,
    ) -> Result<(), RuntimeError> {
        let _guard = self.navigation_write.lock().await;
        let machine = self.machine_for(machine_id).await?;
        let mut settings = self.settings().await?;
        write_file_navigation(&mut settings, machine.id.as_str(), &state);
        self.save_settings(settings).await?;
        Ok(())
    }

    pub fn save_file_navigation_blocking(
        &self,
        machine_id: &str,
        state: FileNavigationState,
    ) -> Result<(), RuntimeError> {
        block_on(self.save_file_navigation(machine_id, state))
    }

    pub async fn export_native_backup(
        &self,
        password: &str,
        destination: &Path,
    ) -> Result<NativeBackupExport, RuntimeError> {
        let destination = absolute_export_path(destination)?;
        if path_exists(&destination)? {
            return Err(RuntimeError::InvalidArgument(
                "备份目标已存在，拒绝覆盖".to_owned(),
            ));
        }
        let repository = self.repository()?;
        let stamp = temporary_stamp();
        let mut staged = StagedFiles::default();
        let snapshot = staged.push(
            self.paths
                .data_dir
                .join(format!(".native-backup-export-{stamp}.sqlite3")),
        );
        repository.backup_to(&snapshot)?;
        let database = fs::read(&snapshot)
            .map_err(|error| RuntimeError::io("读取备份快照", &snapshot, error))?;
        let key_file =
            read_optional_backup_component(&self.paths.key_file, 32, "读取工作区密钥文件")?;
        let known_hosts = read_optional_backup_component(
            &self.paths.data_dir.join("known-hosts"),
            MAX_NATIVE_KNOWN_HOSTS_BYTES,
            "读取 known_hosts",
        )?;
        let encrypted = encrypt_native_backup(
            &NativeBackupData {
                database,
                key_file,
                known_hosts,
            },
            password,
            None,
        )?;
        write_new_private(&destination, &encrypted.bytes)?;
        Ok(NativeBackupExport {
            path: destination,
            bytes: encrypted.bytes.len() as u64,
            created_at: encrypted.metadata.created_at,
        })
    }

    pub fn export_native_backup_blocking(
        &self,
        password: &str,
        destination: &Path,
    ) -> Result<NativeBackupExport, RuntimeError> {
        block_on(self.export_native_backup(password, destination))
    }

    pub async fn restore_native_backup(
        &self,
        password: &str,
        backup_path: &Path,
    ) -> Result<NativeBackupRestore, RuntimeError> {
        self.mcp_service().cancel_for_lock();
        self.remote_desktops.close_all();
        let backup_path = absolute_existing_path(backup_path, "读取加密备份")?;
        let metadata = fs::symlink_metadata(&backup_path)
            .map_err(|error| RuntimeError::io("读取加密备份", &backup_path, error))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(RuntimeError::invalid_path(
                &backup_path,
                "备份路径不是普通文件",
            ));
        }
        if metadata.len() > MAX_BACKUP_BYTES as u64 {
            return Err(RuntimeError::InvalidArgument(
                "备份文件超过安全上限".to_owned(),
            ));
        }
        let mut file = fs::File::open(&backup_path)
            .map_err(|error| RuntimeError::io("读取加密备份", &backup_path, error))?;
        let mut encrypted = Vec::new();
        std::io::Read::by_ref(&mut file)
            .take(MAX_BACKUP_BYTES as u64 + 1)
            .read_to_end(&mut encrypted)
            .map_err(|error| RuntimeError::io("读取加密备份", &backup_path, error))?;
        if encrypted.len() > MAX_BACKUP_BYTES {
            return Err(RuntimeError::InvalidArgument(
                "备份文件超过安全上限".to_owned(),
            ));
        }
        let mut data = decrypt_native_backup(&encrypted, password)?;
        if data.database.len() > MAX_NATIVE_DATABASE_BYTES {
            return Err(RuntimeError::InvalidArgument(
                "备份中的数据库超过安全上限".to_owned(),
            ));
        }

        let stamp = temporary_stamp();
        let mut staged = StagedFiles::default();
        let staged_database = staged.push(
            self.paths
                .data_dir
                .join(format!(".native-backup-restore-{stamp}.sqlite3")),
        );
        write_new_private(&staged_database, &data.database)?;
        validate_database(&staged_database).map_err(RuntimeError::Storage)?;
        let staged_key = data
            .key_file
            .as_ref()
            .map(|bytes| -> Result<PathBuf, RuntimeError> {
                let path = self
                    .paths
                    .data_dir
                    .join(format!(".native-backup-restore-{stamp}.key"));
                write_new_private(&path, bytes)?;
                Ok(path)
            })
            .transpose()?;
        if let Some(path) = staged_key.as_ref() {
            staged.paths.push(path.clone());
        }
        let staged_hosts = data
            .known_hosts
            .as_ref()
            .map(|bytes| -> Result<PathBuf, RuntimeError> {
                let path = self
                    .paths
                    .data_dir
                    .join(format!(".native-backup-restore-{stamp}.known-hosts"));
                write_new_private(&path, bytes)?;
                Ok(path)
            })
            .transpose()?;
        if let Some(path) = staged_hosts.as_ref() {
            staged.paths.push(path.clone());
        }
        data.database.zeroize();
        if let Some(bytes) = data.key_file.as_mut() {
            bytes.zeroize();
        }
        if let Some(bytes) = data.known_hosts.as_mut() {
            bytes.zeroize();
        }

        if let Some(manager) = self.initialized_browser_manager()? {
            let _ = manager.close_all().await;
        }
        if let Some(manager) = self.initialized_port_forwards()? {
            manager.close_all().await;
        }
        let repository = self.repository()?;
        let recovery_directory = self.paths.data_dir.join("backup-recovery");
        ensure_private_directory(&recovery_directory)?;
        let recovery_database = recovery_directory.join(format!("pre-restore-{stamp}.sqlite3"));
        repository.backup_to(&recovery_database)?;
        let old_key =
            read_optional_backup_component(&self.paths.key_file, 32, "保存恢复前密钥文件")?;
        let old_hosts = read_optional_backup_component(
            &self.paths.data_dir.join("known-hosts"),
            MAX_NATIVE_KNOWN_HOSTS_BYTES,
            "保存恢复前 known_hosts",
        )?;
        let recovery_key = old_key
            .as_ref()
            .map(|bytes| -> Result<PathBuf, RuntimeError> {
                let path = recovery_directory.join(format!("pre-restore-{stamp}.key"));
                write_new_private(&path, bytes)?;
                Ok(path)
            })
            .transpose()?;
        let recovery_known_hosts = old_hosts
            .as_ref()
            .map(|bytes| -> Result<PathBuf, RuntimeError> {
                let path = recovery_directory.join(format!("pre-restore-{stamp}.known-hosts"));
                write_new_private(&path, bytes)?;
                Ok(path)
            })
            .transpose()?;
        drop(repository);

        let mut state = self.state()?;
        *state = RuntimeState::Locked(RuntimeStatus::Locked {
            has_password: false,
            has_vault: false,
        });
        let installed = (|| -> Result<RuntimeState, RuntimeError> {
            remove_database_auxiliary_files(&self.paths.database)?;
            replace_regular_file(&staged_database, &self.paths.database)?;
            install_optional_regular_file(staged_key.as_deref(), &self.paths.key_file)?;
            install_optional_regular_file(
                staged_hosts.as_deref(),
                &self.paths.data_dir.join("known-hosts"),
            )?;
            reopen_runtime_state(&self.paths)
        })();
        match installed {
            Ok(new_state) => {
                let status = new_state.status();
                *state = new_state;
                Ok(NativeBackupRestore {
                    status,
                    recovery_path: recovery_database,
                })
            }
            Err(error) => {
                let rollback = rollback_restored_workspace(
                    &self.paths,
                    &recovery_database,
                    recovery_key.as_deref(),
                    recovery_known_hosts.as_deref(),
                    old_key.is_some(),
                    old_hosts.is_some(),
                    &stamp,
                );
                let reopened = reopen_runtime_state(&self.paths);
                match (rollback, reopened) {
                    (Ok(()), Ok(old_state)) => {
                        *state = old_state;
                        Err(error)
                    }
                    (rollback, reopened) => {
                        let rollback_error = match rollback {
                            Ok(()) => "ok".to_owned(),
                            Err(error) => error.to_string(),
                        };
                        let reopen_error = match reopened {
                            Ok(_) => "ok".to_owned(),
                            Err(error) => error.to_string(),
                        };
                        Err(RuntimeError::Internal(format!(
                            "恢复失败且自动回滚未完整成功: restore={error}; rollback={rollback_error}; reopen={reopen_error}"
                        )))
                    }
                }
            }
        }
    }

    pub fn restore_native_backup_blocking(
        &self,
        password: &str,
        backup_path: &Path,
    ) -> Result<NativeBackupRestore, RuntimeError> {
        block_on(self.restore_native_backup(password, backup_path))
    }

    pub async fn browser_info(&self) -> Result<BrowserInfo, RuntimeError> {
        Ok(self.browser_manager().await?.info())
    }

    pub fn browser_info_blocking(&self) -> Result<BrowserInfo, RuntimeError> {
        browser_runtime()?.block_on(self.browser_info())
    }

    pub async fn open_browser(
        &self,
        machine_id: &str,
        initial_url: &str,
    ) -> Result<BrowserOpenResult, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        ensure_ssh_protocol(&machine, "内网浏览器")?;
        Ok(self
            .browser_manager()
            .await?
            .open(machine_id, initial_url)
            .await?)
    }

    pub fn open_browser_blocking(
        &self,
        machine_id: &str,
        initial_url: &str,
    ) -> Result<BrowserOpenResult, RuntimeError> {
        browser_runtime()?.block_on(self.open_browser(machine_id, initial_url))
    }

    pub fn browser_list(
        &self,
    ) -> Result<Vec<orbit_platform::browser_manager::BrowserProcessInfo>, RuntimeError> {
        let Some(manager) = self.initialized_browser_manager()? else {
            return Ok(Vec::new());
        };
        Ok(manager.list())
    }

    pub async fn close_browsers(&self) -> Result<bool, RuntimeError> {
        let Some(manager) = self.initialized_browser_manager()? else {
            return Ok(false);
        };
        Ok(manager.close_all().await)
    }

    pub fn close_browsers_blocking(&self) -> Result<bool, RuntimeError> {
        browser_runtime()?.block_on(self.close_browsers())
    }

    pub async fn start_local_forward(
        &self,
        machine_id: &str,
        local_port: u16,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<PortForwardInfo, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        if machine.status == MachineStatus::Offline {
            return Err(RuntimeError::InvalidArgument(
                "节点离线，无法启动端口转发".to_owned(),
            ));
        }
        let config = self.resolved_ssh_config(&machine).await?;
        let node_name = if machine.name.trim().is_empty() {
            machine.host.clone()
        } else {
            machine.name.clone()
        };
        self.port_forwards()?
            .start(
                machine.id.as_str(),
                &node_name,
                config,
                local_port,
                remote_host,
                remote_port,
            )
            .await
    }

    pub fn start_local_forward_blocking(
        &self,
        machine_id: &str,
        local_port: u16,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<PortForwardInfo, RuntimeError> {
        browser_runtime()?.block_on(self.start_local_forward(
            machine_id,
            local_port,
            remote_host,
            remote_port,
        ))
    }

    pub async fn list_local_forwards(&self) -> Result<Vec<PortForwardInfo>, RuntimeError> {
        Ok(self.port_forwards()?.list().await)
    }

    pub fn list_local_forwards_blocking(&self) -> Result<Vec<PortForwardInfo>, RuntimeError> {
        browser_runtime()?.block_on(self.list_local_forwards())
    }

    pub async fn stop_local_forward(&self, id: u64) -> Result<bool, RuntimeError> {
        if let Some(manager) = self.initialized_port_forwards()? {
            manager.stop(id).await
        } else {
            Ok(false)
        }
    }

    pub fn stop_local_forward_blocking(&self, id: u64) -> Result<bool, RuntimeError> {
        browser_runtime()?.block_on(self.stop_local_forward(id))
    }

    pub async fn close_all_local_forwards(&self) -> Result<(), RuntimeError> {
        if let Some(manager) = self.initialized_port_forwards()? {
            manager.close_all().await;
        }
        Ok(())
    }

    pub fn close_all_local_forwards_blocking(&self) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.close_all_local_forwards())
    }

    pub async fn start_remote_forward(
        &self,
        machine_id: &str,
        bind_host: &str,
        bind_port: u16,
        local_host: &str,
        local_port: u16,
    ) -> Result<RemotePortForwardInfo, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        if machine.status == MachineStatus::Offline {
            return Err(RuntimeError::InvalidArgument(
                "节点离线，无法启动远程端口转发".to_owned(),
            ));
        }
        let config = self.resolved_ssh_config(&machine).await?;
        let node_name = if machine.name.trim().is_empty() {
            machine.host.clone()
        } else {
            machine.name.clone()
        };
        self.port_forwards()?
            .start_remote(
                config,
                machine.id.as_str(),
                &node_name,
                bind_host,
                bind_port,
                orbit_transport::TcpTarget::new(local_host, local_port)?,
            )
            .await
    }

    pub fn start_remote_forward_blocking(
        &self,
        machine_id: &str,
        bind_host: &str,
        bind_port: u16,
        local_host: &str,
        local_port: u16,
    ) -> Result<RemotePortForwardInfo, RuntimeError> {
        browser_runtime()?.block_on(
            self.start_remote_forward(machine_id, bind_host, bind_port, local_host, local_port),
        )
    }

    pub async fn list_remote_forwards(&self) -> Result<Vec<RemotePortForwardInfo>, RuntimeError> {
        Ok(self.port_forwards()?.list_remote().await)
    }

    pub fn list_remote_forwards_blocking(
        &self,
    ) -> Result<Vec<RemotePortForwardInfo>, RuntimeError> {
        browser_runtime()?.block_on(self.list_remote_forwards())
    }

    pub async fn stop_remote_forward(&self, id: u64) -> Result<bool, RuntimeError> {
        if let Some(manager) = self.initialized_port_forwards()? {
            manager.stop(id).await
        } else {
            Ok(false)
        }
    }

    pub fn stop_remote_forward_blocking(&self, id: u64) -> Result<bool, RuntimeError> {
        browser_runtime()?.block_on(self.stop_remote_forward(id))
    }

    pub async fn start_local_proxy(
        &self,
        machine_id: &str,
        local_port: u16,
    ) -> Result<LocalProxyInfo, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        if machine.status == MachineStatus::Offline {
            return Err(RuntimeError::InvalidArgument(
                "节点离线，无法启动 SOCKS/HTTP 代理".to_owned(),
            ));
        }
        let config = self.resolved_ssh_config(&machine).await?;
        let node_name = if machine.name.trim().is_empty() {
            machine.host.clone()
        } else {
            machine.name.clone()
        };
        self.port_forwards()?
            .start_local_proxy(machine.id.as_str(), &node_name, config, local_port)
            .await
    }

    pub fn start_local_proxy_blocking(
        &self,
        machine_id: &str,
        local_port: u16,
    ) -> Result<LocalProxyInfo, RuntimeError> {
        browser_runtime()?.block_on(self.start_local_proxy(machine_id, local_port))
    }

    pub async fn list_local_proxies(&self) -> Result<Vec<LocalProxyInfo>, RuntimeError> {
        Ok(self.port_forwards()?.list_local_proxies().await)
    }

    pub fn list_local_proxies_blocking(&self) -> Result<Vec<LocalProxyInfo>, RuntimeError> {
        browser_runtime()?.block_on(self.list_local_proxies())
    }

    pub async fn stop_local_proxy(&self, id: u64) -> Result<bool, RuntimeError> {
        if let Some(manager) = self.initialized_port_forwards()? {
            manager.stop(id).await
        } else {
            Ok(false)
        }
    }

    pub fn stop_local_proxy_blocking(&self, id: u64) -> Result<bool, RuntimeError> {
        browser_runtime()?.block_on(self.stop_local_proxy(id))
    }

    pub async fn start_remote_socks(
        &self,
        machine_id: &str,
        bind_host: &str,
        bind_port: u16,
    ) -> Result<RemoteSocksInfo, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        if machine.status == MachineStatus::Offline {
            return Err(RuntimeError::InvalidArgument(
                "节点离线，无法启动远程 SOCKS".to_owned(),
            ));
        }
        let config = self.resolved_ssh_config(&machine).await?;
        let node_name = if machine.name.trim().is_empty() {
            machine.host.clone()
        } else {
            machine.name.clone()
        };
        self.port_forwards()?
            .start_remote_socks(
                config,
                machine.id.as_str(),
                &node_name,
                bind_host,
                bind_port,
            )
            .await
    }

    pub fn start_remote_socks_blocking(
        &self,
        machine_id: &str,
        bind_host: &str,
        bind_port: u16,
    ) -> Result<RemoteSocksInfo, RuntimeError> {
        browser_runtime()?.block_on(self.start_remote_socks(machine_id, bind_host, bind_port))
    }

    pub async fn list_remote_socks(&self) -> Result<Vec<RemoteSocksInfo>, RuntimeError> {
        Ok(self.port_forwards()?.list_remote_socks().await)
    }

    pub fn list_remote_socks_blocking(&self) -> Result<Vec<RemoteSocksInfo>, RuntimeError> {
        browser_runtime()?.block_on(self.list_remote_socks())
    }

    pub async fn stop_remote_socks(&self, id: u64) -> Result<bool, RuntimeError> {
        if let Some(manager) = self.initialized_port_forwards()? {
            manager.stop(id).await
        } else {
            Ok(false)
        }
    }

    pub fn stop_remote_socks_blocking(&self, id: u64) -> Result<bool, RuntimeError> {
        browser_runtime()?.block_on(self.stop_remote_socks(id))
    }

    pub async fn probe_host_key(&self, machine_id: &str) -> Result<HostKeyProbe, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        ensure_ssh_protocol(&machine, "SSH 主机密钥探测")?;
        if !machine.proxy_jump.is_empty() {
            let repository = self.repository()?;
            validate_proxy_jump_chain(repository.as_ref(), &machine).await?;
            return Err(RuntimeError::InvalidArgument(
                "跳板机节点需要通过已验证的 known_hosts 主机密钥连接".to_owned(),
            ));
        }
        Ok(probe_host_key(
            &machine.host,
            machine.port,
            CancellationToken::new(),
            SshTimeouts::default(),
        )
        .await?)
    }

    pub fn probe_host_key_blocking(&self, machine_id: &str) -> Result<HostKeyProbe, RuntimeError> {
        browser_runtime()?.block_on(self.probe_host_key(machine_id))
    }

    pub async fn trust_host_key(
        &self,
        machine_id: &str,
        probe: &HostKeyProbe,
    ) -> Result<PublicMachine, RuntimeError> {
        let id = MachineId::parse(machine_id)?;
        let repository = self.repository()?;
        let mut machine = repository
            .get(&id)
            .await?
            .ok_or_else(|| orbit_domain::OrbitError::not_found("节点", id.as_str()))?;
        ensure_ssh_protocol(&machine, "SSH 主机密钥固定")?;
        if !machine.host.eq_ignore_ascii_case(&probe.host) || machine.port != probe.port {
            return Err(RuntimeError::InvalidArgument(
                "主机密钥探测结果与节点目标不匹配".to_owned(),
            ));
        }
        let (fingerprint, algorithm) = orbit_transport::verify_public_key_fingerprint(
            &probe.public_key,
            &probe.fingerprint,
        )
        .map_err(|error| RuntimeError::InvalidArgument(format!("主机公钥校验失败: {error}")))?;
        let record = upsert_known_host_line(
            &self.paths.data_dir.join("known-hosts"),
            &machine.host,
            machine.port,
            &probe.public_key,
        )?;
        if record.fingerprint != fingerprint {
            return Err(RuntimeError::InvalidArgument(
                "主机公钥与声明的指纹不一致".to_owned(),
            ));
        }
        machine.host_key.fingerprint = fingerprint;
        machine.host_key.algorithm = algorithm;
        machine.host_key.verified_at = now_ms();
        machine.updated_at = now_ms();
        if !repository.update(machine.clone()).await? {
            return Err(orbit_domain::OrbitError::not_found("节点", id.as_str()).into());
        }
        Ok(machine.public_view())
    }

    pub fn trust_host_key_blocking(
        &self,
        machine_id: &str,
        probe: &HostKeyProbe,
    ) -> Result<PublicMachine, RuntimeError> {
        browser_runtime()?.block_on(self.trust_host_key(machine_id, probe))
    }

    pub async fn reset_host_key(&self, machine_id: &str) -> Result<PublicMachine, RuntimeError> {
        let id = MachineId::parse(machine_id)?;
        let repository = self.repository()?;
        let mut machine = repository
            .get(&id)
            .await?
            .ok_or_else(|| orbit_domain::OrbitError::not_found("节点", id.as_str()))?;
        ensure_ssh_protocol(&machine, "SSH 主机密钥重置")?;
        remove_known_host_keys(
            &self.paths.data_dir.join("known-hosts"),
            &machine.host,
            machine.port,
        )?;
        machine.host_key.clear();
        machine.updated_at = now_ms();
        if !repository.update(machine.clone()).await? {
            return Err(orbit_domain::OrbitError::not_found("节点", id.as_str()).into());
        }
        Ok(machine.public_view())
    }

    pub fn reset_host_key_blocking(&self, machine_id: &str) -> Result<PublicMachine, RuntimeError> {
        browser_runtime()?.block_on(self.reset_host_key(machine_id))
    }

    pub async fn check_node(&self, machine_id: &str) -> Result<PublicMachine, RuntimeError> {
        let id = MachineId::parse(machine_id)?;
        let machine = self.machine_for(machine_id).await?;
        let started = Instant::now();
        let result = match machine.protocol {
            MachineProtocol::Ssh => {
                let config = self.resolved_ssh_config(&machine).await?;
                match SshConnection::connect(&config, CancellationToken::new()).await {
                    Ok(connection) => {
                        let _ = connection.close().await;
                        Ok(())
                    }
                    Err(error) => Err(error.into()),
                }
            }
            MachineProtocol::Ftp | MachineProtocol::Ftps => {
                let config = ftp_config_for_machine(&machine, None);
                match config {
                    Ok(config) => ftp_test_connection_impl(&config).await.map(|_| ()),
                    Err(error) => Err(error),
                }
            }
            MachineProtocol::Telnet => self.probe_telnet_connection(&machine).await,
        };
        let report = match result {
            Ok(()) => MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(now_ms()),
                latency_ms: Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
                refresh_error: None,
            },
            Err(error) => MachineStatusReport {
                status: MachineStatus::Offline,
                checked_at: Some(now_ms()),
                latency_ms: None,
                refresh_error: Some(format_status_error(&error)),
            },
        };
        Ok(self.service()?.record_status(&id, report, now_ms()).await?)
    }

    pub fn check_node_blocking(&self, machine_id: &str) -> Result<PublicMachine, RuntimeError> {
        browser_runtime()?.block_on(self.check_node(machine_id))
    }

    pub async fn open_terminal(
        &self,
        machine_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalSession, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        match machine.protocol {
            MachineProtocol::Ssh => {}
            MachineProtocol::Telnet => {
                return Err(RuntimeError::InvalidArgument(
                    "Telnet 节点请使用专用 Telnet 终端入口".to_owned(),
                ));
            }
            MachineProtocol::Ftp | MachineProtocol::Ftps => {
                return Err(RuntimeError::InvalidArgument(format!(
                    "{} 不支持终端，请在文件工作台中使用",
                    machine.protocol.label()
                )));
            }
        }
        let repository = self.repository()?;
        let known_hosts = self.paths.data_dir.join("known-hosts");
        let (config, auth_prompts) =
            build_terminal_ssh_config_resolved(repository.as_ref(), &machine, &known_hosts).await?;
        start_terminal_session_with_auth(config, cols, rows, auth_prompts)
    }

    pub fn open_terminal_blocking(
        &self,
        machine_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalSession, RuntimeError> {
        browser_runtime()?.block_on(self.open_terminal(machine_id, cols, rows))
    }

    pub async fn open_telnet_terminal(
        &self,
        machine_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TelnetSession, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        if machine.protocol != MachineProtocol::Telnet {
            return Err(RuntimeError::InvalidArgument(format!(
                "{} 节点不能启动 Telnet 会话",
                machine.protocol.label()
            )));
        }
        if !machine.proxy_jump.is_empty() {
            return Err(RuntimeError::InvalidArgument(
                "Telnet 不支持 ProxyJump 跳板链路".to_owned(),
            ));
        }
        let config = TelnetRuntimeConfig::new(machine.host, machine.port);
        start_telnet_session(config, cols, rows)
    }

    pub fn open_telnet_terminal_blocking(
        &self,
        machine_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TelnetSession, RuntimeError> {
        browser_runtime()?.block_on(self.open_telnet_terminal(machine_id, cols, rows))
    }

    pub async fn test_ftp_connection(
        &self,
        machine_id: &str,
    ) -> Result<FtpConnectionTest, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = ftp_config_for_machine(&machine, None)?;
        ftp_test_connection_impl(&config).await
    }

    pub fn test_ftp_connection_blocking(
        &self,
        machine_id: &str,
    ) -> Result<FtpConnectionTest, RuntimeError> {
        browser_runtime()?.block_on(self.test_ftp_connection(machine_id))
    }

    pub async fn list_ftp_directory(
        &self,
        machine_id: &str,
        path: Option<&str>,
    ) -> Result<FtpDirectoryListing, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = ftp_config_for_machine(&machine, None)?;
        ftp_list_directory_impl(&config, path).await
    }

    pub fn list_ftp_directory_blocking(
        &self,
        machine_id: &str,
        path: Option<&str>,
    ) -> Result<FtpDirectoryListing, RuntimeError> {
        browser_runtime()?.block_on(self.list_ftp_directory(machine_id, path))
    }

    pub async fn download_ftp_file(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<FtpDownloadedFile, RuntimeError> {
        let id = MachineId::parse(machine_id)?;
        let machine = self.machine_for(machine_id).await?;
        let config = ftp_config_for_machine(&machine, None)?;
        let directory = self.paths.data_dir.join("downloads").join(id.as_str());
        fs::create_dir_all(&directory)
            .map_err(|error| RuntimeError::io("创建 FTP 下载目录", &directory, error))?;
        let local_path = directory.join(sanitize_download_name(remote_path));
        ftp_download_file_impl(
            &config,
            remote_path,
            &local_path,
            FtpLocalWritePolicy::Overwrite,
        )
        .await
    }

    pub fn download_ftp_file_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<FtpDownloadedFile, RuntimeError> {
        browser_runtime()?.block_on(self.download_ftp_file(machine_id, remote_path))
    }

    pub async fn upload_ftp_file(
        &self,
        machine_id: &str,
        local_path: &Path,
        remote_path: &str,
        cancel: CancellationToken,
    ) -> Result<FtpUploadedFile, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = ftp_config_for_machine(&machine, Some(cancel))?;
        ftp_upload_file_impl(&config, local_path, remote_path).await
    }

    pub fn upload_ftp_file_blocking(
        &self,
        machine_id: &str,
        local_path: &Path,
        remote_path: &str,
        cancel: CancellationToken,
    ) -> Result<FtpUploadedFile, RuntimeError> {
        browser_runtime()?.block_on(self.upload_ftp_file(
            machine_id,
            local_path,
            remote_path,
            cancel,
        ))
    }

    pub async fn make_ftp_directory(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<String, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = ftp_config_for_machine(&machine, None)?;
        ftp_make_directory_impl(&config, remote_path).await
    }

    pub fn make_ftp_directory_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<String, RuntimeError> {
        browser_runtime()?.block_on(self.make_ftp_directory(machine_id, remote_path))
    }

    pub async fn rename_ftp_entry(
        &self,
        machine_id: &str,
        from_path: &str,
        to_path: &str,
    ) -> Result<String, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = ftp_config_for_machine(&machine, None)?;
        ftp_rename_entry_impl(&config, from_path, to_path).await
    }

    pub fn rename_ftp_entry_blocking(
        &self,
        machine_id: &str,
        from_path: &str,
        to_path: &str,
    ) -> Result<String, RuntimeError> {
        browser_runtime()?.block_on(self.rename_ftp_entry(machine_id, from_path, to_path))
    }

    pub async fn remove_ftp_entry(
        &self,
        machine_id: &str,
        remote_path: &str,
        recursive: bool,
    ) -> Result<FtpRemoval, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = ftp_config_for_machine(&machine, None)?;
        ftp_remove_entry_impl(&config, remote_path, recursive).await
    }

    pub fn remove_ftp_entry_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
        recursive: bool,
    ) -> Result<FtpRemoval, RuntimeError> {
        browser_runtime()?.block_on(self.remove_ftp_entry(machine_id, remote_path, recursive))
    }

    async fn probe_telnet_connection(&self, machine: &Machine) -> Result<(), RuntimeError> {
        if !machine.proxy_jump.is_empty() {
            return Err(RuntimeError::InvalidArgument(
                "Telnet 不支持 ProxyJump 跳板链路".to_owned(),
            ));
        }
        let config = TelnetConfig::new(machine.host.clone(), machine.port)
            .with_terminal_type(crate::telnet::DEFAULT_TELNET_TERMINAL_TYPE)
            .with_size(80, 24)
            .with_timeouts(
                crate::telnet::DEFAULT_TELNET_CONNECT_TIMEOUT,
                crate::telnet::DEFAULT_TELNET_IDLE_TIMEOUT,
            )
            .with_cancel(CancellationToken::new());
        let mut client = TelnetClient::connect(config).await?;
        client.close();
        Ok(())
    }

    pub async fn list_sftp_directory(
        &self,
        machine_id: &str,
        path: &str,
    ) -> Result<SftpDirectory, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        list_directory_with_config(config, path).await
    }

    pub fn list_sftp_directory_blocking(
        &self,
        machine_id: &str,
        path: &str,
    ) -> Result<SftpDirectory, RuntimeError> {
        browser_runtime()?.block_on(self.list_sftp_directory(machine_id, path))
    }

    pub async fn download_sftp_file(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<DownloadedFile, RuntimeError> {
        let id = MachineId::parse(machine_id)?;
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        let filename = sanitize_download_name(remote_path);
        let local_path = self
            .paths
            .data_dir
            .join("downloads")
            .join(id.as_str())
            .join(filename);
        let bytes = download_file_with_config(config, remote_path, &local_path).await?;
        Ok(DownloadedFile { local_path, bytes })
    }

    pub fn download_sftp_file_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<DownloadedFile, RuntimeError> {
        browser_runtime()?.block_on(self.download_sftp_file(machine_id, remote_path))
    }

    pub async fn download_sftp_directory(
        &self,
        machine_id: &str,
        remote_path: &str,
        local_parent: &Path,
    ) -> Result<DownloadedDirectory, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        download_directory_with_config(config, remote_path, local_parent).await
    }

    pub fn download_sftp_directory_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
        local_parent: &Path,
    ) -> Result<DownloadedDirectory, RuntimeError> {
        browser_runtime()?.block_on(self.download_sftp_directory(
            machine_id,
            remote_path,
            local_parent,
        ))
    }

    pub async fn upload_sftp_file<F>(
        &self,
        machine_id: &str,
        local_path: &Path,
        remote_path: &str,
        cancel: CancellationToken,
        on_progress: F,
    ) -> Result<UploadedFile, RuntimeError>
    where
        F: FnMut(u64, Option<u64>) + Send,
    {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        let bytes =
            upload_file_with_config(config, local_path, remote_path, cancel, on_progress).await?;
        Ok(UploadedFile {
            remote_path: remote_path.to_owned(),
            bytes,
        })
    }

    pub fn upload_sftp_file_blocking<F>(
        &self,
        machine_id: &str,
        local_path: &Path,
        remote_path: &str,
        cancel: CancellationToken,
        on_progress: F,
    ) -> Result<UploadedFile, RuntimeError>
    where
        F: FnMut(u64, Option<u64>) + Send,
    {
        browser_runtime()?.block_on(self.upload_sftp_file(
            machine_id,
            local_path,
            remote_path,
            cancel,
            on_progress,
        ))
    }

    pub async fn read_sftp_text_file(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<TextFile, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        read_text_file_with_config(config, remote_path).await
    }

    pub fn read_sftp_text_file_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<TextFile, RuntimeError> {
        browser_runtime()?.block_on(self.read_sftp_text_file(machine_id, remote_path))
    }

    pub async fn read_sftp_hex_preview(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<HexPreview, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        read_hex_preview_with_config(config, remote_path).await
    }

    pub fn read_sftp_hex_preview_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<HexPreview, RuntimeError> {
        browser_runtime()?.block_on(self.read_sftp_hex_preview(machine_id, remote_path))
    }

    pub async fn save_sftp_text_file(
        &self,
        machine_id: &str,
        remote_path: &str,
        content: &str,
        expected: Option<&FileRevision>,
        encoding: TextEncoding,
        line_ending: LineEnding,
    ) -> Result<TextFile, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        save_text_file_with_config(
            config,
            remote_path,
            content,
            expected,
            encoding,
            line_ending,
        )
        .await
    }

    pub fn save_sftp_text_file_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
        content: &str,
        expected: Option<&FileRevision>,
        encoding: TextEncoding,
        line_ending: LineEnding,
    ) -> Result<TextFile, RuntimeError> {
        browser_runtime()?.block_on(self.save_sftp_text_file(
            machine_id,
            remote_path,
            content,
            expected,
            encoding,
            line_ending,
        ))
    }

    pub async fn create_sftp_directory(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<String, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        create_directory_with_config(config, remote_path).await
    }

    pub fn create_sftp_directory_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<String, RuntimeError> {
        browser_runtime()?.block_on(self.create_sftp_directory(machine_id, remote_path))
    }

    pub async fn rename_sftp_entry(
        &self,
        machine_id: &str,
        old_path: &str,
        new_path: &str,
    ) -> Result<String, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        rename_entry_with_config(config, old_path, new_path).await
    }

    pub fn rename_sftp_entry_blocking(
        &self,
        machine_id: &str,
        old_path: &str,
        new_path: &str,
    ) -> Result<String, RuntimeError> {
        browser_runtime()?.block_on(self.rename_sftp_entry(machine_id, old_path, new_path))
    }

    pub async fn set_sftp_permissions(
        &self,
        machine_id: &str,
        remote_path: &str,
        mode: u32,
    ) -> Result<(), RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        set_permissions_with_config(config, remote_path, mode).await
    }

    pub fn set_sftp_permissions_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
        mode: u32,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.set_sftp_permissions(machine_id, remote_path, mode))
    }

    pub async fn copy_sftp_entry(
        &self,
        machine_id: &str,
        source_path: &str,
        target_path: &str,
    ) -> Result<String, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        copy_entry_with_config(config, source_path, target_path).await
    }

    pub fn copy_sftp_entry_blocking(
        &self,
        machine_id: &str,
        source_path: &str,
        target_path: &str,
    ) -> Result<String, RuntimeError> {
        browser_runtime()?.block_on(self.copy_sftp_entry(machine_id, source_path, target_path))
    }

    pub async fn delete_sftp_entry(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<(), RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        delete_entry_with_config(config, remote_path).await
    }

    pub fn delete_sftp_entry_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.delete_sftp_entry(machine_id, remote_path))
    }

    pub async fn search_remote_files(
        &self,
        machine_id: &str,
        query: RemoteSearchQuery,
    ) -> Result<Vec<RemoteSearchEntry>, RuntimeError> {
        let _ = build_remote_search_command(&query)?;
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        search_files_impl(&config, query, CancellationToken::new()).await
    }

    pub fn search_remote_files_blocking(
        &self,
        machine_id: &str,
        query: RemoteSearchQuery,
    ) -> Result<Vec<RemoteSearchEntry>, RuntimeError> {
        browser_runtime()?.block_on(self.search_remote_files(machine_id, query))
    }

    pub async fn export_remote_search(
        &self,
        machine_id: &str,
        query: RemoteSearchQuery,
        format: FileSearchExportFormat,
        destination_directory: &Path,
    ) -> Result<PathBuf, RuntimeError> {
        let entries = self.search_remote_files(machine_id, query).await?;
        let content = match format {
            FileSearchExportFormat::Json => export_search_json(&entries)?,
            FileSearchExportFormat::Csv => export_search_csv(&entries),
        };
        write_search_export(destination_directory, format, &content).await
    }

    pub fn export_remote_search_blocking(
        &self,
        machine_id: &str,
        query: RemoteSearchQuery,
        format: FileSearchExportFormat,
        destination_directory: &Path,
    ) -> Result<PathBuf, RuntimeError> {
        browser_runtime()?.block_on(self.export_remote_search(
            machine_id,
            query,
            format,
            destination_directory,
        ))
    }

    pub async fn plan_remote_batch_rename(
        &self,
        machine_id: &str,
        root: &str,
        names: &[String],
        rule: &BatchRenameRule,
    ) -> Result<BatchRenamePlan, RuntimeError> {
        let _machine = self.machine_for(machine_id).await?;
        plan_rename_impl(root, names, rule)
    }

    pub fn plan_remote_batch_rename_blocking(
        &self,
        machine_id: &str,
        root: &str,
        names: &[String],
        rule: &BatchRenameRule,
    ) -> Result<BatchRenamePlan, RuntimeError> {
        browser_runtime()?.block_on(self.plan_remote_batch_rename(machine_id, root, names, rule))
    }

    pub async fn execute_remote_batch_rename(
        &self,
        machine_id: &str,
        plan: &BatchRenamePlan,
    ) -> Result<usize, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        execute_rename_impl(&config, plan, CancellationToken::new()).await
    }

    pub fn execute_remote_batch_rename_blocking(
        &self,
        machine_id: &str,
        plan: &BatchRenamePlan,
    ) -> Result<usize, RuntimeError> {
        browser_runtime()?.block_on(self.execute_remote_batch_rename(machine_id, plan))
    }

    pub async fn download_remote_url(
        &self,
        machine_id: &str,
        request: RemoteDownloadRequest,
    ) -> Result<RemoteDownloadOutcome, RuntimeError> {
        let _ = build_remote_download_command(&request)?;
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        download_url_impl(&config, request, CancellationToken::new()).await
    }

    pub fn download_remote_url_blocking(
        &self,
        machine_id: &str,
        request: RemoteDownloadRequest,
    ) -> Result<RemoteDownloadOutcome, RuntimeError> {
        browser_runtime()?.block_on(self.download_remote_url(machine_id, request))
    }

    pub async fn compress_remote_archive(
        &self,
        machine_id: &str,
        request: ArchiveCompressRequest,
    ) -> Result<String, RuntimeError> {
        let _ = build_archive_compress_command(&request)?;
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        compress_archive_impl(&config, request, CancellationToken::new()).await
    }

    pub fn compress_remote_archive_blocking(
        &self,
        machine_id: &str,
        request: ArchiveCompressRequest,
    ) -> Result<String, RuntimeError> {
        browser_runtime()?.block_on(self.compress_remote_archive(machine_id, request))
    }

    pub async fn inspect_remote_archive(
        &self,
        machine_id: &str,
        archive_path: &str,
        format: crate::file_tools::ArchiveFormat,
    ) -> Result<Vec<String>, RuntimeError> {
        let _ = build_archive_list_command(format, archive_path)?;
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        inspect_archive_impl(&config, archive_path, format, CancellationToken::new()).await
    }

    pub fn inspect_remote_archive_blocking(
        &self,
        machine_id: &str,
        archive_path: &str,
        format: crate::file_tools::ArchiveFormat,
    ) -> Result<Vec<String>, RuntimeError> {
        browser_runtime()?.block_on(self.inspect_remote_archive(machine_id, archive_path, format))
    }

    pub async fn extract_remote_archive(
        &self,
        machine_id: &str,
        request: ArchiveExtractRequest,
    ) -> Result<usize, RuntimeError> {
        let _ = build_archive_extract_command(&request)?;
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        extract_archive_impl(&config, request, CancellationToken::new()).await
    }

    pub fn extract_remote_archive_blocking(
        &self,
        machine_id: &str,
        request: ArchiveExtractRequest,
    ) -> Result<usize, RuntimeError> {
        browser_runtime()?.block_on(self.extract_remote_archive(machine_id, request))
    }

    pub async fn system_inventory(
        &self,
        machine_id: &str,
    ) -> Result<SystemInventory, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;
        collect_inventory_with_config(&config).await
    }

    pub fn system_inventory_blocking(
        &self,
        machine_id: &str,
    ) -> Result<SystemInventory, RuntimeError> {
        browser_runtime()?.block_on(self.system_inventory(machine_id))
    }

    pub async fn system_compose_capture_snapshot(
        &self,
        machine_id: &str,
        project: &str,
        config_files: &str,
    ) -> Result<ComposeSnapshotSummary, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        if machine.status == MachineStatus::Offline {
            return Err(RuntimeError::InvalidArgument(
                "节点离线，无法读取 Compose 快照".to_owned(),
            ));
        }
        let config = self.resolved_ssh_config(&machine).await?;
        capture_compose_snapshot_with_config(
            &config,
            &self.paths().data_dir,
            machine_id,
            project,
            config_files,
            ComposeSnapshotReason::Manual,
        )
        .await
    }

    pub fn system_compose_capture_snapshot_blocking(
        &self,
        machine_id: &str,
        project: &str,
        config_files: &str,
    ) -> Result<ComposeSnapshotSummary, RuntimeError> {
        browser_runtime()?.block_on(self.system_compose_capture_snapshot(
            machine_id,
            project,
            config_files,
        ))
    }

    pub async fn system_compose_diff_with_current(
        &self,
        machine_id: &str,
        project: &str,
        config_files: &str,
        snapshot_id: &str,
    ) -> Result<ComposeSnapshotDiff, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        if machine.status == MachineStatus::Offline {
            return Err(RuntimeError::InvalidArgument(
                "节点离线，无法比较 Compose 当前状态".to_owned(),
            ));
        }
        let config = self.resolved_ssh_config(&machine).await?;
        diff_compose_snapshot_with_current_with_config(
            &config,
            &self.paths().data_dir,
            machine_id,
            project,
            config_files,
            snapshot_id,
        )
        .await
    }

    pub fn system_compose_diff_with_current_blocking(
        &self,
        machine_id: &str,
        project: &str,
        config_files: &str,
        snapshot_id: &str,
    ) -> Result<ComposeSnapshotDiff, RuntimeError> {
        browser_runtime()?.block_on(self.system_compose_diff_with_current(
            machine_id,
            project,
            config_files,
            snapshot_id,
        ))
    }

    pub async fn system_operation(
        &self,
        machine_id: &str,
        operation: SystemOperation,
    ) -> Result<String, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        if machine.status == MachineStatus::Offline {
            return Err(RuntimeError::InvalidArgument(
                "节点离线，无法执行系统操作".to_owned(),
            ));
        }
        let config = self.resolved_ssh_config(&machine).await?;
        if let SystemOperation::RestoreComposeSnapshot {
            project,
            config_files,
            snapshot_id,
        } = &operation
        {
            return restore_compose_snapshot_with_config(
                &config,
                &self.paths().data_dir,
                machine_id,
                project,
                config_files,
                snapshot_id,
            )
            .await;
        }
        run_operation_with_config(&config, &operation).await
    }

    pub fn system_operation_blocking(
        &self,
        machine_id: &str,
        operation: SystemOperation,
    ) -> Result<String, RuntimeError> {
        browser_runtime()?.block_on(self.system_operation(machine_id, operation))
    }

    pub(crate) async fn machine_for(&self, machine_id: &str) -> Result<Machine, RuntimeError> {
        let id = MachineId::parse(machine_id)?;
        let repository = self.repository()?;
        repository
            .get(&id)
            .await?
            .ok_or_else(|| orbit_domain::OrbitError::not_found("节点", id.as_str()).into())
    }

    pub(crate) async fn resolved_ssh_config(
        &self,
        machine: &Machine,
    ) -> Result<SshConfig, RuntimeError> {
        ensure_ssh_protocol(machine, "SSH 连接")?;
        let repository = self.repository()?;
        let known_hosts = self.paths.data_dir.join("known-hosts");
        Ok(build_ssh_config_resolved(repository.as_ref(), machine, &known_hosts).await?)
    }

    fn state(&self) -> Result<MutexGuard<'_, RuntimeState>, RuntimeError> {
        self.state
            .lock()
            .map_err(|_| RuntimeError::Internal("runtime state mutex poisoned".to_owned()))
    }

    fn service(&self) -> Result<Arc<NodeService>, RuntimeError> {
        match &*self.state()? {
            RuntimeState::Open(open) => Ok(open.service.clone()),
            RuntimeState::Locked(_) => Err(RuntimeError::Locked),
        }
    }

    pub(crate) fn repository(&self) -> Result<Arc<SqliteWorkspace>, RuntimeError> {
        match &*self.state()? {
            RuntimeState::Open(open) => Ok(open.repository.clone()),
            RuntimeState::Locked(_) => Err(RuntimeError::Locked),
        }
    }

    fn port_forwards(&self) -> Result<Arc<PortForwardManager>, RuntimeError> {
        match &*self.state()? {
            RuntimeState::Open(open) => Ok(Arc::clone(&open.port_forwards)),
            RuntimeState::Locked(_) => Err(RuntimeError::Locked),
        }
    }

    fn initialized_port_forwards(&self) -> Result<Option<Arc<PortForwardManager>>, RuntimeError> {
        match &*self.state()? {
            RuntimeState::Open(open) => Ok(Some(Arc::clone(&open.port_forwards))),
            RuntimeState::Locked(_) => Ok(None),
        }
    }

    pub(crate) fn remote_desktops(&self) -> &Arc<RemoteDesktopRegistry> {
        &self.remote_desktops
    }

    pub(crate) fn mcp_service(&self) -> &Arc<McpService> {
        &self.mcp
    }

    pub(crate) fn mcp_context(&self) -> Option<McpRuntimeContext> {
        let state = self.state().ok()?;
        match &*state {
            RuntimeState::Open(open) => Some(McpRuntimeContext {
                paths: self.paths.clone(),
                repository: Arc::clone(&open.repository),
                port_forwards: Arc::clone(&open.port_forwards),
            }),
            RuntimeState::Locked(_) => None,
        }
    }

    fn browser_parts(&self) -> Result<BrowserParts, RuntimeError> {
        let state = self.state()?;
        match &*state {
            RuntimeState::Open(open) => Ok(BrowserParts {
                repository: open.repository.clone(),
                browser: Arc::clone(&open.browser),
                data_directory: self.paths.data_dir.clone(),
            }),
            RuntimeState::Locked(_) => Err(RuntimeError::Locked),
        }
    }

    fn initialized_browser_manager(&self) -> Result<Option<BrowserManager>, RuntimeError> {
        let state = self.state()?;
        match &*state {
            RuntimeState::Open(open) => Ok(open.browser.get().cloned()),
            RuntimeState::Locked(_) => Err(RuntimeError::Locked),
        }
    }

    async fn browser_manager(&self) -> Result<BrowserManager, RuntimeError> {
        let parts = self.browser_parts()?;
        let manager = parts
            .browser
            .get_or_try_init(|| async {
                Ok::<_, RuntimeError>(build_browser_manager(
                    parts.repository,
                    &parts.data_directory,
                ))
            })
            .await?;
        Ok(manager.clone())
    }
}

impl RuntimeState {
    fn status(&self) -> RuntimeStatus {
        match self {
            Self::Locked(status) => *status,
            Self::Open(open) => open.status,
        }
    }
}

fn open_unprotected(
    paths: &RuntimePaths,
    inspection: &Inspection,
) -> Result<OpenState, RuntimeError> {
    if !security_is_empty(&inspection.security) {
        return Err(RuntimeError::InvalidSecurity(
            "unprotected bootstrap received protected workspace metadata".to_owned(),
        ));
    }
    let data_key = match read_key_file(&paths.key_file)? {
        Some(key) => key,
        None if inspection.has_encrypted_secrets() => return Err(RuntimeError::DataKeyMissing),
        None => {
            ensure_private_data_dir(&paths.data_dir)?;
            let key = DataKey::generate()?;
            write_key_file_atomic(&paths.key_file, &key)?;
            key
        }
    };
    let codec = SecretCodec::new(data_key);
    let opened = open_sqlite_and_import(paths, inspection, codec.clone())?;
    if !security_is_empty(&opened.workspace.security_sections()?) {
        return Err(RuntimeError::InvalidSecurity(
            "workspace contains security metadata after unprotected bootstrap".to_owned(),
        ));
    }
    opened.workspace.unlock_session()?;
    Ok(OpenState {
        repository: opened.workspace,
        service: opened.service,
        browser: Arc::new(OnceCell::new()),
        port_forwards: Arc::new(PortForwardManager::new()),
        codec,
        status: RuntimeStatus::Open {
            has_password: false,
        },
    })
}

fn unlock_protected(
    paths: &RuntimePaths,
    inspection: &Inspection,
    password: &str,
) -> Result<OpenState, RuntimeError> {
    let (data_key, password_hash, vault) = if let Some(vault) = &inspection.security.vault {
        let data_key = vault.unwrap(password).map_err(map_unlock_vault_error)?;
        let hash_check = inspection
            .security
            .password_hash
            .as_deref()
            .map(|stored| verify_password_hash(password, stored));
        let password_hash = match hash_check {
            Some(verification) if verification.ok && !verification.legacy => inspection
                .security
                .password_hash
                .clone()
                .unwrap_or_default(),
            _ => hash_password_scrypt(password)?,
        };
        (data_key, password_hash, vault.clone())
    } else if let Some(stored_hash) = &inspection.security.password_hash {
        let verification = verify_password_hash(password, stored_hash);
        if !verification.ok {
            return Err(RuntimeError::PasswordIncorrect);
        }
        let data_key = match read_key_file(&paths.key_file)? {
            Some(key) => key,
            None if !inspection.has_encrypted_secrets() => DataKey::generate()?,
            None => return Err(RuntimeError::DataKeyMissing),
        };
        let password_hash = hash_password_scrypt(password)?;
        let vault = VaultEnvelope::wrap(&data_key, password)?;
        (data_key, password_hash, vault)
    } else {
        return Err(RuntimeError::InvalidSecurity(
            "protected workspace has neither password hash nor vault".to_owned(),
        ));
    };

    let codec = SecretCodec::new(data_key);
    let opened = open_sqlite_and_import(paths, inspection, codec.clone())?;
    opened
        .workspace
        .set_security_sections(Some(&password_hash), Some(&vault))?;
    remove_key_file(&paths.key_file)?;
    opened.workspace.unlock_session()?;
    Ok(OpenState {
        repository: opened.workspace,
        service: opened.service,
        browser: Arc::new(OnceCell::new()),
        port_forwards: Arc::new(PortForwardManager::new()),
        codec,
        status: RuntimeStatus::Open { has_password: true },
    })
}

fn open_sqlite_and_import(
    paths: &RuntimePaths,
    inspection: &Inspection,
    codec: SecretCodec,
) -> Result<OpenedWorkspace, RuntimeError> {
    ensure_private_data_dir(&paths.data_dir)?;
    let workspace = Arc::new(SqliteWorkspace::open(&paths.database, codec)?);
    if inspection.needs_import {
        workspace.import_legacy_file(&paths.legacy_json, ImportOptions::default())?;
    }
    let nodes: Arc<dyn NodeRepository> = workspace.clone();
    let settings: Arc<dyn WorkspaceStore> = workspace.clone();
    let service = Arc::new(NodeService::new(nodes, settings));
    Ok(OpenedWorkspace { workspace, service })
}

fn ensure_private_data_dir(path: &Path) -> Result<(), RuntimeError> {
    fs::create_dir_all(path)
        .map_err(|error| RuntimeError::io("create data directory", path, error))?;
    let metadata = fs::metadata(path)
        .map_err(|error| RuntimeError::io("inspect data directory", path, error))?;
    if !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(
            path,
            "data directory path is not a directory",
        ));
    }
    orbit_storage::restrict_private_path(path, true)
        .map_err(|error| RuntimeError::io("restrict data directory", path, error))?;
    Ok(())
}

fn map_unlock_vault_error(error: VaultError) -> RuntimeError {
    match error {
        VaultError::AuthenticationFailed => RuntimeError::PasswordIncorrect,
        error => RuntimeError::Vault(error),
    }
}

fn map_ai_error(error: AiError) -> RuntimeError {
    match error {
        AiError::InvalidConfig(_)
        | AiError::InvalidUrl(_)
        | AiError::InvalidSession(_)
        | AiError::InvalidToolCall(_)
        | AiError::InvalidToolPolicy(_)
        | AiError::InvalidCustomTool(_)
        | AiError::InvalidKnowledge(_)
        | AiError::ApprovalNotFound(_)
        | AiError::TooManyToolRounds { .. }
        | AiError::Export(_) => RuntimeError::InvalidArgument(error.to_string()),
        error => RuntimeError::Internal(format!("AI operation failed: {error}")),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

fn encode_ai_provider(
    config: &AiProviderConfig,
    codec: &SecretCodec,
) -> Result<Value, RuntimeError> {
    config
        .validate()
        .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))?;
    let mut object = Map::new();
    object.insert("id".to_owned(), Value::String(config.id.clone()));
    object.insert("name".to_owned(), Value::String(config.name.clone()));
    object.insert(
        "base_url".to_owned(),
        Value::String(config.base_url.clone()),
    );
    object.insert("model".to_owned(), Value::String(config.model.clone()));
    object.insert(
        "timeout_secs".to_owned(),
        Value::Number(serde_json::Number::from(config.timeout_secs)),
    );
    object.insert(
        "max_context_chars".to_owned(),
        Value::Number(serde_json::Number::from(
            u64::try_from(config.max_context_chars).unwrap_or(u64::MAX),
        )),
    );
    if !config.headers.is_empty() {
        let headers = serde_json::to_string(&config.headers)
            .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))?;
        object.insert(
            "headersEnc".to_owned(),
            Value::String(codec.encrypt(&headers)?),
        );
    }
    if let Some(api_key) = config.api_key().filter(|key| !key.is_empty()) {
        object.insert(
            "apiKeyEnc".to_owned(),
            Value::String(codec.encrypt(api_key)?),
        );
    }
    Ok(Value::Object(object))
}

fn decode_ai_providers(
    settings: &WorkspaceSettings,
    codec: &SecretCodec,
) -> Result<Vec<AiProviderConfig>, RuntimeError> {
    let Some(providers) = settings.extra.get(AI_PROVIDERS_SETTING_KEY) else {
        return Ok(Vec::new());
    };
    let providers = providers.as_array().ok_or_else(|| {
        RuntimeError::InvalidArgument("AI provider settings must be an array".to_owned())
    })?;
    providers
        .iter()
        .map(|provider| decode_ai_provider(provider, codec))
        .collect()
}

fn decode_ai_provider(
    value: &Value,
    codec: &SecretCodec,
) -> Result<AiProviderConfig, RuntimeError> {
    let object = value.as_object().ok_or_else(|| {
        RuntimeError::InvalidArgument("AI provider entry must be an object".to_owned())
    })?;
    let required = |field: &str| {
        object
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| {
                RuntimeError::InvalidArgument(format!("AI provider entry is missing '{field}'"))
            })
    };
    let timeout_secs = object
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(60);
    let max_context_chars = object
        .get("max_context_chars")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(orbit_ai::DEFAULT_CONTEXT_BUDGET_CHARS);
    let mut config = AiProviderConfig::new(
        required("id")?,
        required("name")?,
        required("base_url")?,
        required("model")?,
    )
    .with_timeout_secs(timeout_secs)
    .with_max_context_chars(max_context_chars);
    if let Some(encoded) = object.get("headersEnc").and_then(Value::as_str) {
        let headers = codec.decrypt(encoded)?;
        config.headers = serde_json::from_str(&headers)
            .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))?;
    }
    if let Some(encoded) = object.get("apiKeyEnc").and_then(Value::as_str) {
        config = config.with_api_key(codec.decrypt(encoded)?);
    }
    config
        .validate()
        .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))?;
    Ok(config)
}

fn decode_ai_sessions(
    settings: &WorkspaceSettings,
    codec: &SecretCodec,
) -> Result<Vec<ChatSession>, RuntimeError> {
    let Some(encoded) = settings.extra.get(AI_SESSIONS_SETTING_KEY) else {
        return Ok(Vec::new());
    };
    let encoded = encoded.as_str().ok_or_else(|| {
        RuntimeError::InvalidArgument("AI session settings must be an encrypted string".to_owned())
    })?;
    let plaintext = codec.decrypt(encoded)?;
    let document: Value = serde_json::from_str(&plaintext)
        .map_err(|error| RuntimeError::InvalidArgument(format!("invalid AI sessions: {error}")))?;
    if document.get("version").and_then(Value::as_u64) != Some(u64::from(AI_SESSIONS_VERSION)) {
        return Err(RuntimeError::InvalidArgument(
            "unsupported AI session settings version".to_owned(),
        ));
    }
    let sessions = document
        .get("sessions")
        .cloned()
        .ok_or_else(|| RuntimeError::InvalidArgument("AI sessions field is missing".to_owned()))?;
    let sessions: Vec<ChatSession> = serde_json::from_value(sessions)
        .map_err(|error| RuntimeError::InvalidArgument(format!("invalid AI sessions: {error}")))?;
    for session in &sessions {
        session
            .validate()
            .map_err(|error| RuntimeError::InvalidArgument(error.to_string()))?;
    }
    Ok(sessions)
}

fn read_file_navigation(settings: &WorkspaceSettings, machine_id: &str) -> FileNavigationState {
    let root = settings
        .extra
        .get(FILE_NAVIGATION_KEY)
        .and_then(Value::as_object);
    FileNavigationState {
        bookmarks: read_navigation_paths(root, "bookmarks", machine_id),
        recent: read_navigation_paths(root, "recent", machine_id),
    }
}

fn read_navigation_paths(
    root: Option<&Map<String, Value>>,
    field: &str,
    machine_id: &str,
) -> Vec<String> {
    root.and_then(|root| root.get(field))
        .and_then(Value::as_object)
        .and_then(|paths| paths.get(machine_id))
        .and_then(Value::as_array)
        .map(|paths| {
            paths
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|path| normalize_navigation_path(path).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn write_file_navigation(
    settings: &mut WorkspaceSettings,
    machine_id: &str,
    state: &FileNavigationState,
) {
    let root = settings
        .extra
        .entry(FILE_NAVIGATION_KEY.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !root.is_object() {
        *root = Value::Object(Map::new());
    }
    let root = root.as_object_mut().expect("navigation root is an object");
    write_navigation_field(
        root,
        "bookmarks",
        machine_id,
        &state.bookmarks,
        MAX_FILE_BOOKMARKS,
    );
    write_navigation_field(
        root,
        "recent",
        machine_id,
        &state.recent,
        MAX_RECENT_DIRECTORIES,
    );
}

fn write_navigation_field(
    root: &mut Map<String, Value>,
    field: &str,
    machine_id: &str,
    paths: &[String],
    limit: usize,
) {
    let field_value = root
        .entry(field.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !field_value.is_object() {
        *field_value = Value::Object(Map::new());
    }
    let mut normalized = Vec::new();
    for path in paths {
        let Ok(path) = normalize_navigation_path(path) else {
            continue;
        };
        if normalized.iter().any(|existing| existing == &path) {
            continue;
        }
        normalized.push(path);
        if normalized.len() == limit {
            break;
        }
    }
    field_value
        .as_object_mut()
        .expect("navigation field is an object")
        .insert(machine_id.to_owned(), json!(normalized));
}

fn normalize_navigation_path(path: &str) -> Result<String, ()> {
    let mut path = path.trim().trim_end_matches('/').to_owned();
    if path.is_empty() {
        path = "/".to_owned();
    }
    if !path.starts_with('/') || path.contains('\0') || path.split('/').any(|part| part == "..") {
        return Err(());
    }
    Ok(path)
}

fn ensure_ssh_protocol(machine: &Machine, operation: &str) -> Result<(), RuntimeError> {
    if machine.protocol == MachineProtocol::Ssh {
        return Ok(());
    }
    Err(RuntimeError::InvalidArgument(format!(
        "{operation}仅支持 SSH 节点；{} 节点（{}）不支持该功能",
        machine.protocol.label(),
        machine.protocol.as_str()
    )))
}

fn ftp_config_for_machine(
    machine: &Machine,
    cancel: Option<CancellationToken>,
) -> Result<FtpRuntimeConfig, RuntimeError> {
    if !matches!(
        machine.protocol,
        MachineProtocol::Ftp | MachineProtocol::Ftps
    ) {
        return Err(RuntimeError::InvalidArgument(format!(
            "{} 节点不能使用 FTP 文件操作",
            machine.protocol.label()
        )));
    }
    if machine.auth_method != orbit_domain::AuthMethod::Password {
        return Err(RuntimeError::InvalidArgument(format!(
            "{} 仅支持用户名和密码认证",
            machine.protocol.label()
        )));
    }
    if !machine.proxy_jump.is_empty() {
        return Err(RuntimeError::InvalidArgument(format!(
            "{} 不支持 ProxyJump 跳板链路",
            machine.protocol.label()
        )));
    }
    let mut config = FtpRuntimeConfig::from_machine(machine, Some(machine.port))?;
    if machine.protocol == MachineProtocol::Ftps {
        config = config.with_security(FtpSecurity::ExplicitTls);
    }
    if let Some(cancel) = cancel {
        config = config.with_cancel(cancel);
    }
    Ok(config)
}

fn format_status_error(error: &RuntimeError) -> String {
    let detail = match error {
        RuntimeError::Transport(transport) => transport.to_string(),
        other => other.to_string(),
    };
    let detail: String = detail
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(180)
        .collect();
    format!("{}: {}", error.code(), detail.trim())
}

#[derive(Default)]
struct StagedFiles {
    paths: Vec<PathBuf>,
}

impl StagedFiles {
    fn push(&mut self, path: PathBuf) -> PathBuf {
        self.paths.push(path.clone());
        path
    }
}

impl Drop for StagedFiles {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
    }
}

static BACKUP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn temporary_stamp() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        BACKUP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

fn absolute_export_path(path: &Path) -> Result<PathBuf, RuntimeError> {
    if path.as_os_str().is_empty() {
        return Err(RuntimeError::InvalidArgument("备份路径不能为空".to_owned()));
    }
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        let current = std::env::current_dir()
            .map_err(|error| RuntimeError::io("解析备份路径", path, error))?;
        Ok(current.join(path))
    }
}

fn absolute_existing_path(path: &Path, action: &'static str) -> Result<PathBuf, RuntimeError> {
    let path = absolute_export_path(path)?;
    if !path_exists(&path)? {
        return Err(RuntimeError::invalid_path(&path, "文件不存在"));
    }
    let _ = action;
    Ok(path)
}

fn path_exists(path: &Path) -> Result<bool, RuntimeError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(RuntimeError::io("检查路径", path, error)),
    }
}

fn read_optional_backup_component(
    path: &Path,
    max_bytes: usize,
    action: &'static str,
) -> Result<Option<Vec<u8>>, RuntimeError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(RuntimeError::io(action, path, error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(RuntimeError::invalid_path(path, "不是普通文件"));
    }
    if metadata.len() > max_bytes as u64 {
        return Err(RuntimeError::InvalidArgument(format!(
            "{} 超过备份大小上限",
            path.display()
        )));
    }
    let bytes = fs::read(path).map_err(|error| RuntimeError::io(action, path, error))?;
    if bytes.len() > max_bytes {
        return Err(RuntimeError::InvalidArgument(format!(
            "{} 超过备份大小上限",
            path.display()
        )));
    }
    Ok(Some(bytes))
}

async fn write_search_export(
    destination_directory: &Path,
    format: FileSearchExportFormat,
    content: &str,
) -> Result<PathBuf, RuntimeError> {
    let metadata = fs::symlink_metadata(destination_directory)
        .map_err(|error| RuntimeError::io("检查搜索导出目录", destination_directory, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(
            destination_directory,
            "搜索导出位置不是普通目录",
        ));
    }
    let directory = fs::canonicalize(destination_directory)
        .map_err(|error| RuntimeError::io("解析搜索导出目录", destination_directory, error))?;
    let stamp = now_ms();
    let extension = format.extension();
    for index in 0..100 {
        let name = if index == 0 {
            format!("orbitdesk-search-{stamp}.{extension}")
        } else {
            format!("orbitdesk-search-{stamp}-{index}.{extension}")
        };
        let path = directory.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = match options.open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(RuntimeError::io("创建搜索导出文件", &path, error)),
        };
        let result = (|| -> Result<(), RuntimeError> {
            orbit_storage::restrict_private_path(&path, false)
                .map_err(|error| RuntimeError::io("限制搜索导出文件权限", &path, error))?;
            file.write_all(content.as_bytes())
                .map_err(|error| RuntimeError::io("写入搜索导出文件", &path, error))?;
            file.sync_all()
                .map_err(|error| RuntimeError::io("同步搜索导出文件", &path, error))?;
            Ok(())
        })();
        drop(file);
        if let Err(error) = result {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        return Ok(path);
    }
    Err(RuntimeError::InvalidArgument(
        "无法为搜索导出创建唯一文件名".to_owned(),
    ))
}

fn write_new_private(path: &Path, bytes: &[u8]) -> Result<(), RuntimeError> {
    if path_exists(path)? {
        return Err(RuntimeError::invalid_path(path, "目标已存在"));
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| RuntimeError::io("创建目录", parent, error))?;
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".{}.tmp", temporary_stamp()));
    let temporary = PathBuf::from(temporary);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let result = (|| -> Result<(), RuntimeError> {
        let mut file = options
            .open(&temporary)
            .map_err(|error| RuntimeError::io("创建临时文件", &temporary, error))?;
        orbit_storage::restrict_private_path(&temporary, false)
            .map_err(|error| RuntimeError::io("限制备份文件权限", &temporary, error))?;
        file.write_all(bytes)
            .map_err(|error| RuntimeError::io("写入临时文件", &temporary, error))?;
        file.sync_all()
            .map_err(|error| RuntimeError::io("同步临时文件", &temporary, error))?;
        drop(file);
        if path_exists(path)? {
            return Err(RuntimeError::invalid_path(path, "目标已存在"));
        }
        fs::rename(&temporary, path).map_err(|error| RuntimeError::io("提交备份文件", path, error))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn ensure_private_directory(path: &Path) -> Result<(), RuntimeError> {
    fs::create_dir_all(path).map_err(|error| RuntimeError::io("创建目录", path, error))?;
    let metadata =
        fs::symlink_metadata(path).map_err(|error| RuntimeError::io("检查目录", path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(path, "不是普通目录"));
    }
    orbit_storage::restrict_private_path(path, true)
        .map_err(|error| RuntimeError::io("限制恢复目录权限", path, error))?;
    Ok(())
}

fn remove_regular_file_if_exists(path: &Path) -> Result<(), RuntimeError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(RuntimeError::io("检查待替换文件", path, error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(RuntimeError::invalid_path(path, "不是普通文件"));
    }
    fs::remove_file(path).map_err(|error| RuntimeError::io("移除旧文件", path, error))
}

fn replace_regular_file(staged: &Path, target: &Path) -> Result<(), RuntimeError> {
    remove_regular_file_if_exists(target)?;
    fs::rename(staged, target).map_err(|error| RuntimeError::io("安装恢复文件", target, error))
}

fn install_optional_regular_file(staged: Option<&Path>, target: &Path) -> Result<(), RuntimeError> {
    match staged {
        Some(staged) => replace_regular_file(staged, target),
        None => remove_regular_file_if_exists(target),
    }
}

fn remove_database_auxiliary_files(database: &Path) -> Result<(), RuntimeError> {
    for suffix in ["-wal", "-shm"] {
        let mut path = database.as_os_str().to_os_string();
        path.push(suffix);
        remove_regular_file_if_exists(Path::new(&path))?;
    }
    Ok(())
}

fn reopen_runtime_state(paths: &RuntimePaths) -> Result<RuntimeState, RuntimeError> {
    let inspection = inspect_workspace(paths)?;
    let status = RuntimeStatus::from_security(&inspection.security);
    if status.is_locked() {
        Ok(RuntimeState::Locked(status))
    } else {
        Ok(RuntimeState::Open(open_unprotected(paths, &inspection)?))
    }
}

fn rollback_restored_workspace(
    paths: &RuntimePaths,
    recovery_database: &Path,
    recovery_key: Option<&Path>,
    recovery_known_hosts: Option<&Path>,
    had_key: bool,
    had_known_hosts: bool,
    stamp: &str,
) -> Result<(), RuntimeError> {
    let mut staged = StagedFiles::default();
    let database = staged.push(
        paths
            .data_dir
            .join(format!(".native-backup-rollback-{stamp}.sqlite3")),
    );
    let bytes = fs::read(recovery_database)
        .map_err(|error| RuntimeError::io("读取恢复前快照", recovery_database, error))?;
    write_new_private(&database, &bytes)?;
    remove_database_auxiliary_files(&paths.database)?;
    replace_regular_file(&database, &paths.database)?;

    if had_key {
        let source = recovery_key
            .ok_or_else(|| RuntimeError::Internal("恢复前密钥文件快照缺失".to_owned()))?;
        let key = staged.push(
            paths
                .data_dir
                .join(format!(".native-backup-rollback-{stamp}.key")),
        );
        let bytes = fs::read(source)
            .map_err(|error| RuntimeError::io("读取恢复前密钥文件", source, error))?;
        write_new_private(&key, &bytes)?;
        replace_regular_file(&key, &paths.key_file)?;
    } else {
        remove_regular_file_if_exists(&paths.key_file)?;
    }

    let known_hosts_path = paths.data_dir.join("known-hosts");
    if had_known_hosts {
        let source = recovery_known_hosts
            .ok_or_else(|| RuntimeError::Internal("恢复前 known_hosts 快照缺失".to_owned()))?;
        let known_hosts = staged.push(
            paths
                .data_dir
                .join(format!(".native-backup-rollback-{stamp}.known-hosts")),
        );
        let bytes = fs::read(source)
            .map_err(|error| RuntimeError::io("读取恢复前 known_hosts", source, error))?;
        write_new_private(&known_hosts, &bytes)?;
        replace_regular_file(&known_hosts, &known_hosts_path)?;
    } else {
        remove_regular_file_if_exists(&known_hosts_path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_proxy_jump_missing<T: std::fmt::Debug>(result: Result<T, RuntimeError>) {
        let error = result.expect_err("operation must fail on missing jump host");
        assert_eq!(error.code(), "SSH_PROXY_JUMP_MISSING", "{error}");
        assert!(error.to_string().contains("jump.example"), "{error}");
    }

    #[test]
    fn runtime_ssh_paths_resolve_proxy_jump_chains_before_connecting() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let created = runtime
            .create_node_blocking(MachineInput {
                name: Some("Jumped target".to_owned()),
                host: Some("target.example".to_owned()),
                port: Some(22),
                user: Some("ops".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(orbit_domain::SecretString::from("secret")),
                proxy_jump: Some("ops@jump.example:22".to_owned()),
                ..MachineInput::default()
            })
            .expect("create target");
        let node_id = created.id.to_string();

        assert_proxy_jump_missing(runtime.probe_host_key_blocking(&node_id));
        assert_proxy_jump_missing(runtime.check_node_blocking(&node_id).map(|_| ()));
        assert_proxy_jump_missing(runtime.open_terminal_blocking(&node_id, 80, 24).map(|_| ()));
        assert_proxy_jump_missing(
            runtime
                .list_sftp_directory_blocking(&node_id, "/")
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .download_sftp_file_blocking(&node_id, "/srv/a.txt")
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .download_sftp_directory_blocking(&node_id, "/srv", temp.path())
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .upload_sftp_file_blocking(
                    &node_id,
                    temp.path(),
                    "/srv/a.txt",
                    CancellationToken::new(),
                    |_, _| {},
                )
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .read_sftp_text_file_blocking(&node_id, "/srv/a.txt")
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .read_sftp_hex_preview_blocking(&node_id, "/srv/a.bin")
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .save_sftp_text_file_blocking(
                    &node_id,
                    "/srv/a.txt",
                    "content",
                    None,
                    TextEncoding::Utf8,
                    LineEnding::Lf,
                )
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .create_sftp_directory_blocking(&node_id, "/srv/new")
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .rename_sftp_entry_blocking(&node_id, "/srv/a", "/srv/b")
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .set_sftp_permissions_blocking(&node_id, "/srv/a", 0o644)
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .copy_sftp_entry_blocking(&node_id, "/srv/a", "/srv/b")
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .delete_sftp_entry_blocking(&node_id, "/srv/a")
                .map(|_| ()),
        );
        assert_proxy_jump_missing(runtime.system_inventory_blocking(&node_id).map(|_| ()));
        assert_proxy_jump_missing(
            runtime
                .system_operation_blocking(&node_id, SystemOperation::SetNtp { enabled: true })
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .start_local_forward_blocking(&node_id, 0, "127.0.0.1", 80)
                .map(|_| ()),
        );
        assert_proxy_jump_missing(runtime.start_local_proxy_blocking(&node_id, 0).map(|_| ()));
        assert_proxy_jump_missing(
            runtime
                .start_remote_socks_blocking(&node_id, "127.0.0.1", 0)
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .search_remote_files_blocking(&node_id, RemoteSearchQuery::new("/srv"))
                .map(|_| ()),
        );
        let rule = BatchRenameRule::default();
        let plan = runtime
            .plan_remote_batch_rename_blocking(&node_id, "/srv", &["a.txt".to_owned()], &rule)
            .expect("batch rename planning stays local and does not require a connection");
        assert_proxy_jump_missing(
            runtime
                .execute_remote_batch_rename_blocking(&node_id, &plan)
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .download_remote_url_blocking(
                    &node_id,
                    RemoteDownloadRequest {
                        url: "https://example.com/a.txt".to_owned(),
                        directory: "/srv".to_owned(),
                        filename: "a.txt".to_owned(),
                    },
                )
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .compress_remote_archive_blocking(
                    &node_id,
                    ArchiveCompressRequest {
                        working_directory: "/srv".to_owned(),
                        entries: vec!["a.txt".to_owned()],
                        archive_path: "/srv/a.zip".to_owned(),
                        format: crate::file_tools::ArchiveFormat::Zip,
                    },
                )
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .inspect_remote_archive_blocking(
                    &node_id,
                    "/srv/a.zip",
                    crate::file_tools::ArchiveFormat::Zip,
                )
                .map(|_| ()),
        );
        assert_proxy_jump_missing(
            runtime
                .extract_remote_archive_blocking(
                    &node_id,
                    ArchiveExtractRequest {
                        archive_path: "/srv/a.zip".to_owned(),
                        destination_directory: "/srv/extracted".to_owned(),
                        format: crate::file_tools::ArchiveFormat::Zip,
                    },
                )
                .map(|_| ()),
        );
    }

    #[test]
    fn search_export_writes_private_unique_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime = browser_runtime().expect("runtime");
        let first = runtime
            .block_on(write_search_export(
                temp.path(),
                FileSearchExportFormat::Json,
                r#"[{"path":"/srv/a"}]"#,
            ))
            .expect("first export");
        let second = runtime
            .block_on(write_search_export(
                temp.path(),
                FileSearchExportFormat::Csv,
                "path\n/srv/a\n",
            ))
            .expect("second export");
        assert_ne!(first, second);
        assert_eq!(
            fs::read_to_string(&first).expect("read json"),
            r#"[{"path":"/srv/a"}]"#
        );
        assert_eq!(
            fs::read_to_string(&second).expect("read csv"),
            "path\n/srv/a\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&first).expect("metadata").permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn file_navigation_round_trips_per_machine_and_filters_invalid_paths() {
        let mut settings = WorkspaceSettings::default();
        write_file_navigation(
            &mut settings,
            "node-a",
            &FileNavigationState {
                bookmarks: vec![
                    "/srv/".to_owned(),
                    "/srv".to_owned(),
                    "/../escape".to_owned(),
                    "relative".to_owned(),
                ],
                recent: vec!["/var/log".to_owned(), "/srv/".to_owned()],
            },
        );
        write_file_navigation(
            &mut settings,
            "node-b",
            &FileNavigationState {
                bookmarks: vec!["/opt".to_owned()],
                recent: Vec::new(),
            },
        );

        let a = read_file_navigation(&settings, "node-a");
        assert_eq!(a.bookmarks, vec!["/srv"]);
        assert_eq!(a.recent, vec!["/var/log", "/srv"]);
        let b = read_file_navigation(&settings, "node-b");
        assert_eq!(b.bookmarks, vec!["/opt"]);
        assert!(b.recent.is_empty());

        let bookmarks = (0..40)
            .map(|index| format!("/directory-{index}"))
            .collect::<Vec<_>>();
        write_file_navigation(
            &mut settings,
            "node-a",
            &FileNavigationState {
                bookmarks,
                recent: Vec::new(),
            },
        );
        assert_eq!(
            read_file_navigation(&settings, "node-a").bookmarks.len(),
            MAX_FILE_BOOKMARKS
        );
        assert_eq!(
            read_file_navigation(&settings, "node-b").bookmarks,
            vec!["/opt"]
        );
    }

    #[test]
    fn ai_api_keys_and_sessions_are_encrypted_at_rest_and_roundtrip() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("open");
        let provider = AiProviderConfig::new(
            "local-ai",
            "Local AI",
            "http://127.0.0.1:11434/v1",
            "qwen-test",
        )
        .with_api_key("sk-runtime-secret")
        .with_header("X-Tenant-Secret", "tenant-secret")
        .with_timeout_secs(45)
        .with_max_context_chars(32_000);
        let providers = runtime
            .save_ai_provider_blocking(provider)
            .expect("save provider");
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].api_key(), Some("sk-runtime-secret"));
        assert_eq!(
            providers[0]
                .headers
                .get("X-Tenant-Secret")
                .map(String::as_str),
            Some("tenant-secret")
        );

        let settings = runtime.settings_blocking().expect("settings");
        let stored = settings
            .extra
            .get(AI_PROVIDERS_SETTING_KEY)
            .expect("stored providers")
            .to_string();
        assert!(!stored.contains("sk-runtime-secret"));
        assert!(!stored.contains("tenant-secret"));
        assert!(stored.contains("apiKeyEnc"));
        assert!(stored.contains("headersEnc"));

        let mut session = ChatSession::new("qwen-test");
        session
            .push_message(orbit_ai::ChatMessage::user("session-private-content"))
            .expect("message");
        runtime
            .save_ai_sessions_blocking(vec![session.clone()])
            .expect("save sessions");
        let settings = runtime.settings_blocking().expect("settings");
        let encrypted_sessions = settings
            .extra
            .get(AI_SESSIONS_SETTING_KEY)
            .expect("stored sessions")
            .as_str()
            .expect("encrypted string");
        assert!(!encrypted_sessions.contains("session-private-content"));
        assert_eq!(
            runtime.list_ai_sessions_blocking().expect("sessions"),
            vec![session]
        );

        let reopened =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("reopen");
        let reopened_provider = reopened.list_ai_providers_blocking().expect("providers");
        assert_eq!(reopened_provider[0].api_key(), Some("sk-runtime-secret"));
        assert_eq!(
            reopened
                .list_ai_sessions_blocking()
                .expect("sessions")
                .len(),
            1
        );
        assert!(
            reopened
                .delete_ai_provider_blocking("local-ai")
                .expect("delete")
                .is_empty()
        );
    }

    #[test]
    fn ai_knowledge_tools_and_audit_are_encrypted_versioned_and_roundtrip() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("open");
        assert!(
            runtime
                .load_ai_knowledge_blocking()
                .expect("default kb")
                .is_empty()
        );
        assert!(
            runtime
                .load_ai_custom_tools_blocking()
                .expect("default tools")
                .is_empty()
        );
        assert!(
            runtime
                .load_ai_tool_audit_blocking()
                .expect("default audit")
                .is_empty()
        );

        let mut knowledge = KnowledgeBase::new();
        knowledge
            .import_text(
                "runbook.md",
                Some("数据库手册"),
                "# 数据库\n\nrunbook-private-content",
            )
            .expect("import knowledge");
        runtime
            .save_ai_knowledge_blocking(&knowledge)
            .expect("save knowledge");

        let template = orbit_ai::CustomToolTemplate::new(
            "grep_logs",
            "日志检索",
            "搜索本机日志",
            json!({
                "type": "object",
                "properties": {"pattern": {"type": "string", "maxLength": 128}},
                "required": ["pattern"],
                "additionalProperties": false
            }),
            "grep -n {{pattern}} /var/log/app.log",
        )
        .expect("template")
        .with_output_limit(2_048)
        .expect("output limit")
        .with_timeout_secs(12)
        .expect("timeout");
        let mut registry = CustomToolRegistry::new();
        registry.upsert(template).expect("upsert template");
        runtime
            .save_ai_custom_tools_blocking(&registry)
            .expect("save custom tools");

        let mut audit = ToolAuditLog::new();
        audit
            .append(orbit_ai::ToolAuditEvent {
                sequence: 1,
                timestamp_ms: 1_700_000_000_000,
                call_id: Some("api_key=sk-audit-private".to_owned()),
                tool_name: Some("grep_logs".to_owned()),
                risk: Some(orbit_ai::ToolRisk::Medium),
                action: orbit_ai::ToolAuditAction::Approved,
                scope: Some(orbit_ai::ToolApprovalScope::Once),
            })
            .expect("append audit");
        runtime
            .save_ai_tool_audit_blocking(&audit)
            .expect("save audit");

        let settings = runtime.settings_blocking().expect("settings");
        for (key, secret) in [
            (AI_KNOWLEDGE_SETTING_KEY, "runbook-private-content"),
            (AI_CUSTOM_TOOLS_SETTING_KEY, "grep -n"),
            (AI_TOOL_AUDIT_SETTING_KEY, "sk-audit-private"),
        ] {
            let stored = settings.extra.get(key).expect("encrypted setting");
            let stored = stored.as_str().expect("encrypted string");
            assert!(!stored.contains(secret));
        }

        let reopened =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("reopen");
        assert_eq!(
            reopened.load_ai_knowledge_blocking().expect("knowledge"),
            knowledge
        );
        assert_eq!(
            reopened
                .load_ai_custom_tools_blocking()
                .expect("custom tools"),
            registry
        );
        assert_eq!(
            reopened.load_ai_tool_audit_blocking().expect("audit"),
            audit
        );

        knowledge.clear();
        registry.clear();
        audit.clear();
        reopened
            .save_ai_knowledge_blocking(&knowledge)
            .expect("clear knowledge");
        reopened
            .save_ai_custom_tools_blocking(&registry)
            .expect("clear tools");
        reopened
            .save_ai_tool_audit_blocking(&audit)
            .expect("clear audit");
        let cleared = reopened.settings_blocking().expect("cleared settings");
        assert!(!cleared.extra.contains_key(AI_KNOWLEDGE_SETTING_KEY));
        assert!(!cleared.extra.contains_key(AI_CUSTOM_TOOLS_SETTING_KEY));
        assert!(!cleared.extra.contains_key(AI_TOOL_AUDIT_SETTING_KEY));
    }
}

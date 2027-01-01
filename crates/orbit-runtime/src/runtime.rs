use std::fmt;
use std::fs;
use std::fs::OpenOptions;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use futures::executor::block_on;
use orbit_core::ports::{NodeRepository, WorkspaceStore};
use orbit_core::{NodeService, NodeUpdate};
use orbit_domain::{
    Machine, MachineId, MachineInput, MachineStatus, MachineStatusReport, PublicMachine,
    WorkspaceSettings,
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
    DirectTcpIpConnector, HostKeyProbe, SshConnection, SshTimeouts, probe_host_key,
    remove_known_host_keys, upsert_known_host_line,
};
use serde_json::{Map, Value, json};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize as _;

use crate::browser::{browser_runtime, build_browser_manager, build_ssh_config};
use crate::error::RuntimeError;
use crate::forward::{PortForwardInfo, PortForwardManager};
use crate::inspect::{Inspection, inspect_workspace, security_is_empty};
use crate::sftp::{
    DownloadedDirectory, DownloadedFile, FileRevision, HexPreview, LineEnding, SftpDirectory,
    TextEncoding, TextFile, UploadedFile, copy_entry, create_directory, delete_entry,
    download_directory, download_file, list_directory, read_hex_preview, read_text_file,
    rename_entry, sanitize_download_name, save_text_file, set_permissions, upload_file,
};
use crate::system::{SystemInventory, SystemOperation, collect_inventory, run_operation};
use crate::terminal::{TerminalSession, start_terminal_session};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePaths {
    pub data_dir: PathBuf,
    pub database: PathBuf,
    pub legacy_json: PathBuf,
    pub key_file: PathBuf,
}

const FILE_NAVIGATION_KEY: &str = "nativeFileNavigation";
const MAX_FILE_BOOKMARKS: usize = 32;
const MAX_RECENT_DIRECTORIES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileNavigationState {
    pub bookmarks: Vec<String>,
    pub recent: Vec<String>,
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
        let config = build_ssh_config(&machine, &self.paths.data_dir.join("known-hosts"))?;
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

    pub async fn probe_host_key(&self, machine_id: &str) -> Result<HostKeyProbe, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        if !machine.proxy_jump.is_empty() {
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
        let config = build_ssh_config(&machine, &self.paths.data_dir.join("known-hosts"))?;
        let started = Instant::now();
        let report = match SshConnection::connect(&config, CancellationToken::new()).await {
            Ok(connection) => {
                let _ = connection.close().await;
                MachineStatusReport {
                    status: MachineStatus::Online,
                    checked_at: Some(now_ms()),
                    latency_ms: Some(
                        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    ),
                    refresh_error: None,
                }
            }
            Err(error) => MachineStatusReport {
                status: MachineStatus::Offline,
                checked_at: Some(now_ms()),
                latency_ms: None,
                refresh_error: Some(format!("{}: {error}", error.code())),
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
        start_terminal_session(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            cols,
            rows,
        )
    }

    pub fn open_terminal_blocking(
        &self,
        machine_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalSession, RuntimeError> {
        browser_runtime()?.block_on(self.open_terminal(machine_id, cols, rows))
    }

    pub async fn list_sftp_directory(
        &self,
        machine_id: &str,
        path: &str,
    ) -> Result<SftpDirectory, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        list_directory(&machine, &self.paths.data_dir.join("known-hosts"), path).await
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
        let filename = sanitize_download_name(remote_path);
        let local_path = self
            .paths
            .data_dir
            .join("downloads")
            .join(id.as_str())
            .join(filename);
        let bytes = download_file(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            remote_path,
            &local_path,
        )
        .await?;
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
        download_directory(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            remote_path,
            local_parent,
        )
        .await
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
        let bytes = upload_file(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            local_path,
            remote_path,
            cancel,
            on_progress,
        )
        .await?;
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
        read_text_file(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            remote_path,
        )
        .await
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
        read_hex_preview(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            remote_path,
        )
        .await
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
        save_text_file(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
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
        create_directory(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            remote_path,
        )
        .await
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
        rename_entry(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            old_path,
            new_path,
        )
        .await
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
        set_permissions(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            remote_path,
            mode,
        )
        .await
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
        copy_entry(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            source_path,
            target_path,
        )
        .await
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
        delete_entry(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            remote_path,
        )
        .await
    }

    pub fn delete_sftp_entry_blocking(
        &self,
        machine_id: &str,
        remote_path: &str,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.delete_sftp_entry(machine_id, remote_path))
    }

    pub async fn system_inventory(
        &self,
        machine_id: &str,
    ) -> Result<SystemInventory, RuntimeError> {
        let machine = self.machine_for(machine_id).await?;
        collect_inventory(&machine, &self.paths.data_dir.join("known-hosts")).await
    }

    pub fn system_inventory_blocking(
        &self,
        machine_id: &str,
    ) -> Result<SystemInventory, RuntimeError> {
        browser_runtime()?.block_on(self.system_inventory(machine_id))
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
        run_operation(
            &machine,
            &self.paths.data_dir.join("known-hosts"),
            &operation,
        )
        .await
    }

    pub fn system_operation_blocking(
        &self,
        machine_id: &str,
        operation: SystemOperation,
    ) -> Result<String, RuntimeError> {
        browser_runtime()?.block_on(self.system_operation(machine_id, operation))
    }

    async fn machine_for(&self, machine_id: &str) -> Result<Machine, RuntimeError> {
        let id = MachineId::parse(machine_id)?;
        let repository = self.repository()?;
        repository
            .get(&id)
            .await?
            .ok_or_else(|| orbit_domain::OrbitError::not_found("节点", id.as_str()).into())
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

    fn repository(&self) -> Result<Arc<SqliteWorkspace>, RuntimeError> {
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
    let opened = open_sqlite_and_import(paths, inspection, SecretCodec::new(data_key))?;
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

    let opened = open_sqlite_and_import(paths, inspection, SecretCodec::new(data_key))?;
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|error| RuntimeError::io("restrict data directory", path, error))?;
    }
    Ok(())
}

fn map_unlock_vault_error(error: VaultError) -> RuntimeError {
    match error {
        VaultError::AuthenticationFailed => RuntimeError::PasswordIncorrect,
        error => RuntimeError::Vault(error),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|error| RuntimeError::io("限制恢复目录权限", path, error))?;
    }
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
}

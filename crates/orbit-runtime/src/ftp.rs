//! Runtime wrappers around the pure Rust FTP / explicit FTPS client.

use std::fmt;
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use orbit_domain::{Machine, SecretString};
use orbit_transport::{
    FtpClient, FtpConfig, MAX_FTP_DIRECTORY_ENTRIES, MAX_FTP_PATH_BYTES, TcpTarget, TransportError,
    normalize_ftp_path,
};
use tokio::io::AsyncWriteExt as _;
use tokio_util::sync::CancellationToken;

use crate::browser::browser_runtime;
use crate::error::RuntimeError;

pub use orbit_transport::{DEFAULT_FTP_MAX_TRANSFER_BYTES, FtpEntry, FtpEntryKind, FtpSecurity};

pub const DEFAULT_FTP_PORT: u16 = 21;
pub const DEFAULT_FTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_FTP_CONTROL_TIMEOUT: Duration = Duration::from_secs(20);
pub const DEFAULT_FTP_DATA_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_FTP_MAX_ENTRIES: usize = MAX_FTP_DIRECTORY_ENTRIES;
pub const MAX_FTP_INLINE_FILE_BYTES: u64 = 1024 * 1024;
pub const MAX_FTP_REMOVE_DEPTH: usize = 64;
pub const MAX_FTP_CREDENTIAL_BYTES: usize = 512;
pub const MAX_FTP_EXTRA_ROOT_CERTIFICATES: usize = 16;

const MAX_FTP_TIMEOUT: Duration = Duration::from_secs(3_600);
const MIN_FTP_TIMEOUT: Duration = Duration::from_millis(1);
const MAX_FTP_EXTRA_ROOT_BYTES: usize = 64 * 1024;
const MAX_LOCAL_FILE_NAME_BYTES: usize = 255;
const FTP_CLOSE_TIMEOUT: Duration = Duration::from_millis(500);
const PARTIAL_CREATE_ATTEMPTS: usize = 16;

static PARTIAL_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct FtpRuntimeConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: SecretString,
    pub security: FtpSecurity,
    pub connect_timeout: Duration,
    pub control_timeout: Duration,
    pub data_timeout: Duration,
    pub passive: bool,
    pub max_entries: usize,
    pub max_transfer_bytes: u64,
    cancel: CancellationToken,
    extra_root_certificates: Vec<Vec<u8>>,
}

impl Default for FtpRuntimeConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: DEFAULT_FTP_PORT,
            username: String::new(),
            password: SecretString::default(),
            security: FtpSecurity::Plain,
            connect_timeout: DEFAULT_FTP_CONNECT_TIMEOUT,
            control_timeout: DEFAULT_FTP_CONTROL_TIMEOUT,
            data_timeout: DEFAULT_FTP_DATA_TIMEOUT,
            passive: true,
            max_entries: DEFAULT_FTP_MAX_ENTRIES,
            max_transfer_bytes: DEFAULT_FTP_MAX_TRANSFER_BYTES,
            cancel: CancellationToken::new(),
            extra_root_certificates: Vec::new(),
        }
    }
}

impl fmt::Debug for FtpRuntimeConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FtpRuntimeConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &"[REDACTED]")
            .field("password", &"[REDACTED]")
            .field("security", &self.security)
            .field("plaintext", &self.security.is_plaintext())
            .field("connect_timeout", &self.connect_timeout)
            .field("control_timeout", &self.control_timeout)
            .field("data_timeout", &self.data_timeout)
            .field("passive", &self.passive)
            .field("max_entries", &self.max_entries)
            .field("max_transfer_bytes", &self.max_transfer_bytes)
            .field(
                "extra_root_certificates",
                &self.extra_root_certificates.len(),
            )
            .finish_non_exhaustive()
    }
}

impl FtpRuntimeConfig {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        username: impl Into<String>,
        password: impl Into<SecretString>,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            username: username.into(),
            password: password.into(),
            ..Self::default()
        }
    }

    /// Builds an FTP configuration from a saved host without modifying it.
    ///
    /// Uses the explicit protocol-aware port when supplied, or the FTP default
    /// port for legacy callers that do not provide an override.
    pub fn from_machine(
        machine: &Machine,
        port_override: Option<u16>,
    ) -> Result<Self, RuntimeError> {
        let config = Self::new(
            machine.host.clone(),
            port_override.unwrap_or(DEFAULT_FTP_PORT),
            machine.user.clone(),
            machine.credentials.auth_value.clone(),
        );
        config.validate()?;
        Ok(config)
    }

    pub fn with_security(mut self, security: FtpSecurity) -> Self {
        self.security = security;
        self
    }

    pub fn with_explicit_tls(mut self) -> Self {
        self.security = FtpSecurity::ExplicitTls;
        self
    }

    pub fn with_passive(mut self, passive: bool) -> Self {
        self.passive = passive;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self.control_timeout = timeout;
        self.data_timeout = timeout;
        self
    }

    pub fn with_timeouts(
        mut self,
        connect_timeout: Duration,
        control_timeout: Duration,
        data_timeout: Duration,
    ) -> Self {
        self.connect_timeout = connect_timeout;
        self.control_timeout = control_timeout;
        self.data_timeout = data_timeout;
        self
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries;
        self
    }

    pub fn with_max_transfer_bytes(mut self, max_transfer_bytes: u64) -> Self {
        self.max_transfer_bytes = max_transfer_bytes;
        self
    }

    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }

    /// Adds a DER-encoded trust anchor for private/test CAs. Native roots and
    /// hostname verification remain enabled.
    pub fn with_extra_root_certificate(mut self, certificate_der: impl Into<Vec<u8>>) -> Self {
        self.extra_root_certificates.push(certificate_der.into());
        self
    }

    pub fn is_plaintext(&self) -> bool {
        self.security.is_plaintext()
    }

    pub fn validate(&self) -> Result<(), RuntimeError> {
        if self.host.is_empty() || self.host != self.host.trim() {
            return Err(ftp_config_error("FTP 主机不能为空或包含首尾空白"));
        }
        TcpTarget::new(&self.host, self.port)
            .map_err(|_| ftp_config_error("FTP 主机或端口无效"))?;
        if !self.passive {
            return Err(RuntimeError::Transport(TransportError::FtpUnsupportedMode));
        }
        if self.username.trim().is_empty() {
            return Err(ftp_config_error("FTP 用户名不能为空"));
        }
        if self.username.len() > MAX_FTP_CREDENTIAL_BYTES
            || self.username.chars().any(char::is_control)
        {
            return Err(ftp_config_error("FTP 用户名无效"));
        }
        if self.password.is_empty() {
            return Err(ftp_config_error("FTP 密码不能为空"));
        }
        if self.password.expose().len() > MAX_FTP_CREDENTIAL_BYTES
            || self.password.expose().chars().any(char::is_control)
        {
            return Err(ftp_config_error("FTP 密码无效"));
        }
        validate_timeout(self.connect_timeout, "FTP 连接超时")?;
        validate_timeout(self.control_timeout, "FTP 控制超时")?;
        validate_timeout(self.data_timeout, "FTP 数据传输超时")?;
        if self.max_entries == 0 || self.max_entries > MAX_FTP_DIRECTORY_ENTRIES {
            return Err(ftp_config_error(format!(
                "FTP 目录条目上限必须在 1 到 {MAX_FTP_DIRECTORY_ENTRIES} 之间"
            )));
        }
        if self.max_transfer_bytes == 0 {
            return Err(ftp_config_error("FTP 最大传输字节必须大于 0"));
        }
        if self.extra_root_certificates.len() > MAX_FTP_EXTRA_ROOT_CERTIFICATES
            || self.extra_root_certificates.iter().any(|certificate| {
                certificate.is_empty() || certificate.len() > MAX_FTP_EXTRA_ROOT_BYTES
            })
        {
            return Err(ftp_config_error("FTP 额外根证书数量或长度超过上限"));
        }
        Ok(())
    }

    fn to_transport_config_with_limit(
        &self,
        max_transfer_bytes: u64,
    ) -> Result<FtpConfig, RuntimeError> {
        self.validate()?;
        let target = TcpTarget::new(&self.host, self.port)
            .map_err(|_| ftp_config_error("FTP 主机或端口无效"))?;
        let mut config = FtpConfig::new(
            target.host().to_owned(),
            self.port,
            self.username.clone(),
            self.password.expose().to_owned(),
        )
        .with_security(self.security)
        .with_passive(self.passive)
        .with_timeouts(
            self.connect_timeout,
            self.control_timeout,
            self.data_timeout,
        )
        .with_max_transfer_bytes(max_transfer_bytes)
        .with_cancel(self.cancel.clone());
        for certificate in &self.extra_root_certificates {
            config = config.with_extra_root_certificate(certificate.clone());
        }
        Ok(config)
    }

    fn to_transport_config(&self) -> Result<FtpConfig, RuntimeError> {
        self.to_transport_config_with_limit(self.max_transfer_bytes)
    }
}

fn validate_timeout(value: Duration, label: &str) -> Result<(), RuntimeError> {
    if value < MIN_FTP_TIMEOUT || value > MAX_FTP_TIMEOUT {
        return Err(ftp_config_error(format!("{label}必须在 1ms 到 3600s 之间")));
    }
    Ok(())
}

fn ftp_config_error(message: impl Into<String>) -> RuntimeError {
    RuntimeError::Transport(TransportError::FtpInvalidConfig(message.into()))
}

fn ftp_path_error() -> RuntimeError {
    RuntimeError::Transport(TransportError::FtpInvalidPath)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpConnectionTest {
    pub host: String,
    pub port: u16,
    pub security: FtpSecurity,
    pub plaintext: bool,
    pub features: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpDirectoryListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<FtpEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpRemoteFile {
    pub path: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FtpLocalWritePolicy {
    #[default]
    RefuseExisting,
    Overwrite,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpDownloadedFile {
    pub remote_path: String,
    pub local_path: PathBuf,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpUploadedFile {
    pub local_path: PathBuf,
    pub remote_path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpRemoval {
    pub path: String,
    pub recursive: bool,
    pub removed_files: u64,
    pub removed_directories: u64,
}

pub async fn ftp_test_connection(
    config: &FtpRuntimeConfig,
) -> Result<FtpConnectionTest, RuntimeError> {
    let transport = config.to_transport_config()?;
    let target = TcpTarget::new(&config.host, config.port)
        .map_err(|_| ftp_config_error("FTP 主机或端口无效"))?;
    let client = FtpClient::connect(transport)
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    let result = FtpConnectionTest {
        host: target.host().to_owned(),
        port: config.port,
        security: client.security(),
        plaintext: client.is_plaintext(),
        features: client.features().to_vec(),
    };
    close_client(client).await;
    Ok(result)
}

pub fn ftp_test_connection_blocking(
    config: &FtpRuntimeConfig,
) -> Result<FtpConnectionTest, RuntimeError> {
    let config = config.clone();
    run_blocking(async move { ftp_test_connection(&config).await })
}

pub async fn ftp_list_directory(
    config: &FtpRuntimeConfig,
    path: Option<&str>,
) -> Result<FtpDirectoryListing, RuntimeError> {
    let transport = config.to_transport_config()?;
    let requested = path
        .map(|value| normalize_remote_path(value, true))
        .transpose()?;
    let mut client = FtpClient::connect(transport)
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    let outcome = async {
        let resolved = resolve_remote_path(&mut client, requested.as_deref(), config).await?;
        let entries = list_entries(&mut client, &resolved, config).await?;
        Ok(FtpDirectoryListing {
            parent: parent_remote_path(&resolved),
            path: resolved,
            entries,
        })
    }
    .await;
    finish_client(client, outcome).await
}

pub fn ftp_list_directory_blocking(
    config: &FtpRuntimeConfig,
    path: Option<&str>,
) -> Result<FtpDirectoryListing, RuntimeError> {
    let config = config.clone();
    let path = path.map(str::to_owned);
    run_blocking(async move { ftp_list_directory(&config, path.as_deref()).await })
}

pub async fn ftp_read_file(
    config: &FtpRuntimeConfig,
    remote_path: &str,
) -> Result<FtpRemoteFile, RuntimeError> {
    if remote_path.ends_with('/') {
        return Err(ftp_path_error());
    }
    let normalized = normalize_remote_path(remote_path, false)?;
    let limit = config.max_transfer_bytes.min(MAX_FTP_INLINE_FILE_BYTES);
    let transport = config.to_transport_config_with_limit(limit)?;
    let mut client = FtpClient::connect(transport)
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    let outcome = async {
        let resolved = resolve_remote_path(&mut client, Some(&normalized), config).await?;
        let bytes = client
            .download(&resolved)
            .await
            .map_err(|error| map_ftp_error(error, config))?;
        Ok(FtpRemoteFile {
            path: resolved,
            bytes,
        })
    }
    .await;
    finish_client(client, outcome).await
}

pub fn ftp_read_file_blocking(
    config: &FtpRuntimeConfig,
    remote_path: &str,
) -> Result<FtpRemoteFile, RuntimeError> {
    let config = config.clone();
    let remote_path = remote_path.to_owned();
    run_blocking(async move { ftp_read_file(&config, &remote_path).await })
}

pub async fn ftp_download_file(
    config: &FtpRuntimeConfig,
    remote_path: &str,
    local_path: &Path,
    policy: FtpLocalWritePolicy,
) -> Result<FtpDownloadedFile, RuntimeError> {
    if remote_path.ends_with('/') {
        return Err(ftp_path_error());
    }
    let normalized = normalize_remote_path(remote_path, false)?;
    let transport = config.to_transport_config()?;
    let (target, parent) = prepare_local_download_target(local_path, policy)?;
    let mut client = FtpClient::connect(transport)
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    let outcome = async {
        let resolved = resolve_remote_path(&mut client, Some(&normalized), config).await?;
        let (mut file, mut partial) = create_partial_file(&parent).await?;
        let transfer = async {
            file.flush()
                .await
                .map_err(|error| RuntimeError::io("刷新 FTP 下载临时文件", &partial.path, error))?;
            let transferred = client
                .retr_to(&resolved, &mut file)
                .await
                .map_err(|error| map_ftp_error(error, config))?;
            file.flush()
                .await
                .map_err(|error| RuntimeError::io("刷新 FTP 下载临时文件", &partial.path, error))?;
            file.sync_all()
                .await
                .map_err(|error| RuntimeError::io("同步 FTP 下载临时文件", &partial.path, error))?;
            Ok::<_, RuntimeError>(transferred)
        }
        .await;
        drop(file);
        let transferred = match transfer {
            Ok(transferred) => transferred,
            Err(error) => {
                drop(partial);
                return Err(error);
            }
        };
        if config.cancel.is_cancelled() {
            drop(partial);
            return Err(map_ftp_error(TransportError::Cancelled, config));
        }
        commit_partial_download(&mut partial, &target, policy)?;
        Ok(FtpDownloadedFile {
            remote_path: resolved,
            local_path: target,
            bytes: transferred,
        })
    }
    .await;
    finish_client(client, outcome).await
}

pub fn ftp_download_file_blocking(
    config: &FtpRuntimeConfig,
    remote_path: &str,
    local_path: &Path,
    policy: FtpLocalWritePolicy,
) -> Result<FtpDownloadedFile, RuntimeError> {
    let config = config.clone();
    let remote_path = remote_path.to_owned();
    let local_path = local_path.to_path_buf();
    run_blocking(async move { ftp_download_file(&config, &remote_path, &local_path, policy).await })
}

pub async fn ftp_upload_file(
    config: &FtpRuntimeConfig,
    local_path: &Path,
    remote_path: &str,
) -> Result<FtpUploadedFile, RuntimeError> {
    if remote_path.ends_with('/') {
        return Err(ftp_path_error());
    }
    let normalized = normalize_remote_path(remote_path, false)?;
    let source = validate_local_upload_source(local_path, config.max_transfer_bytes)?;
    let transport = config.to_transport_config()?;
    let mut client = FtpClient::connect(transport)
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    let outcome = async {
        let resolved = resolve_remote_path(&mut client, Some(&normalized), config).await?;
        let mut file = tokio::fs::File::open(&source)
            .await
            .map_err(|error| RuntimeError::io("打开 FTP 上传源文件", &source, error))?;
        let bytes = match client.stor_from(&resolved, &mut file).await {
            Ok(bytes) => bytes,
            Err(error) => {
                cleanup_failed_upload(&mut client, config, &resolved, &error).await;
                return Err(map_ftp_error(error, config));
            }
        };
        Ok(FtpUploadedFile {
            local_path: source,
            remote_path: resolved,
            bytes,
        })
    }
    .await;
    finish_client(client, outcome).await
}

pub fn ftp_upload_file_blocking(
    config: &FtpRuntimeConfig,
    local_path: &Path,
    remote_path: &str,
) -> Result<FtpUploadedFile, RuntimeError> {
    let config = config.clone();
    let local_path = local_path.to_path_buf();
    let remote_path = remote_path.to_owned();
    run_blocking(async move { ftp_upload_file(&config, &local_path, &remote_path).await })
}

pub async fn ftp_make_directory(
    config: &FtpRuntimeConfig,
    remote_path: &str,
) -> Result<String, RuntimeError> {
    let normalized = normalize_remote_path(remote_path, false)?;
    let transport = config.to_transport_config()?;
    let mut client = FtpClient::connect(transport)
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    let outcome = async {
        let resolved = resolve_remote_path(&mut client, Some(&normalized), config).await?;
        client
            .mkd(&resolved)
            .await
            .map_err(|error| map_ftp_error(error, config))?;
        Ok(resolved)
    }
    .await;
    finish_client(client, outcome).await
}

pub fn ftp_make_directory_blocking(
    config: &FtpRuntimeConfig,
    remote_path: &str,
) -> Result<String, RuntimeError> {
    let config = config.clone();
    let remote_path = remote_path.to_owned();
    run_blocking(async move { ftp_make_directory(&config, &remote_path).await })
}

pub async fn ftp_rename_entry(
    config: &FtpRuntimeConfig,
    from_path: &str,
    to_path: &str,
) -> Result<String, RuntimeError> {
    let from = normalize_remote_path(from_path, false)?;
    let to = normalize_remote_path(to_path, false)?;
    let transport = config.to_transport_config()?;
    let mut client = FtpClient::connect(transport)
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    let outcome = async {
        let resolved_from = resolve_remote_path(&mut client, Some(&from), config).await?;
        let resolved_to = resolve_remote_path(&mut client, Some(&to), config).await?;
        if resolved_from == resolved_to {
            return Ok(resolved_to);
        }
        client
            .rename(&resolved_from, &resolved_to)
            .await
            .map_err(|error| map_ftp_error(error, config))?;
        Ok(resolved_to)
    }
    .await;
    finish_client(client, outcome).await
}

pub fn ftp_rename_entry_blocking(
    config: &FtpRuntimeConfig,
    from_path: &str,
    to_path: &str,
) -> Result<String, RuntimeError> {
    let config = config.clone();
    let from_path = from_path.to_owned();
    let to_path = to_path.to_owned();
    run_blocking(async move { ftp_rename_entry(&config, &from_path, &to_path).await })
}

pub async fn ftp_remove_entry(
    config: &FtpRuntimeConfig,
    remote_path: &str,
    recursive: bool,
) -> Result<FtpRemoval, RuntimeError> {
    let normalized = normalize_remote_path(remote_path, false)?;
    let transport = config.to_transport_config()?;
    let mut client = FtpClient::connect(transport)
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    let outcome =
        async {
            let resolved = resolve_remote_path(&mut client, Some(&normalized), config).await?;
            if resolved == "/" || resolved == "." {
                return Err(ftp_path_error());
            }
            let parent = parent_remote_path(&resolved).ok_or_else(ftp_path_error)?;
            let name = resolved
                .rsplit('/')
                .next()
                .filter(|name| valid_remote_component(name))
                .ok_or_else(ftp_path_error)?;
            let entries =
                list_entries_with_limit(&mut client, &parent, config, MAX_FTP_DIRECTORY_ENTRIES)
                    .await?;
            let entry = entries.into_iter().find(|entry| entry.name == name).ok_or(
                RuntimeError::Transport(TransportError::FtpServer { code: 550 }),
            )?;
            let mut removal = FtpRemoval {
                path: resolved.clone(),
                recursive,
                removed_files: 0,
                removed_directories: 0,
            };
            if !matches!(entry.kind, FtpEntryKind::Directory) {
                client
                    .dele(&resolved)
                    .await
                    .map_err(|error| map_ftp_error(error, config))?;
                removal.removed_files = 1;
                return Ok(removal);
            }
            remove_directory_tree(&mut client, config, &resolved, recursive, &mut removal).await?;
            Ok(removal)
        }
        .await;
    finish_client(client, outcome).await
}

pub fn ftp_remove_entry_blocking(
    config: &FtpRuntimeConfig,
    remote_path: &str,
    recursive: bool,
) -> Result<FtpRemoval, RuntimeError> {
    let config = config.clone();
    let remote_path = remote_path.to_owned();
    run_blocking(async move { ftp_remove_entry(&config, &remote_path, recursive).await })
}

async fn remove_directory_tree(
    client: &mut FtpClient,
    config: &FtpRuntimeConfig,
    root: &str,
    recursive: bool,
    removal: &mut FtpRemoval,
) -> Result<(), RuntimeError> {
    enum Frame {
        Enter { path: String, depth: usize },
        RemoveFile { path: String },
        ExitDirectory { path: String },
    }

    let mut inspected = 0_usize;
    let mut stack = vec![Frame::Enter {
        path: root.to_owned(),
        depth: 0,
    }];
    while let Some(frame) = stack.pop() {
        if config.cancel.is_cancelled() {
            return Err(RuntimeError::Transport(TransportError::Cancelled));
        }
        match frame {
            Frame::RemoveFile { path } => {
                client
                    .dele(&path)
                    .await
                    .map_err(|error| map_ftp_error(error, config))?;
                removal.removed_files = removal.removed_files.saturating_add(1);
            }
            Frame::ExitDirectory { path } => {
                client
                    .rmd(&path)
                    .await
                    .map_err(|error| map_ftp_error(error, config))?;
                removal.removed_directories = removal.removed_directories.saturating_add(1);
            }
            Frame::Enter { path, depth } => {
                if depth > MAX_FTP_REMOVE_DEPTH {
                    return Err(RuntimeError::InvalidArgument(format!(
                        "FTP 目录删除层级超过上限 ({MAX_FTP_REMOVE_DEPTH})"
                    )));
                }
                let entries =
                    list_entries_with_limit(client, &path, config, MAX_FTP_DIRECTORY_ENTRIES)
                        .await?;
                if !recursive {
                    if entries.is_empty() {
                        client
                            .rmd(&path)
                            .await
                            .map_err(|error| map_ftp_error(error, config))?;
                        removal.removed_directories = removal.removed_directories.saturating_add(1);
                        continue;
                    }
                    return Err(RuntimeError::InvalidArgument(
                        "FTP 目录非空，必须显式设置 recursive 确认".to_owned(),
                    ));
                }
                stack.push(Frame::ExitDirectory { path: path.clone() });
                for entry in entries.into_iter().rev() {
                    inspected = inspected.saturating_add(1);
                    if inspected > config.max_entries {
                        return Err(RuntimeError::InvalidArgument(format!(
                            "FTP 递归删除项目数超过上限 ({})",
                            config.max_entries
                        )));
                    }
                    let child = join_remote_child(&path, &entry.name);
                    if matches!(entry.kind, FtpEntryKind::Directory) {
                        stack.push(Frame::Enter {
                            path: child,
                            depth: depth.saturating_add(1),
                        });
                    } else {
                        stack.push(Frame::RemoveFile { path: child });
                    }
                }
            }
        }
    }
    Ok(())
}

async fn list_entries(
    client: &mut FtpClient,
    path: &str,
    config: &FtpRuntimeConfig,
) -> Result<Vec<FtpEntry>, RuntimeError> {
    list_entries_with_limit(client, path, config, config.max_entries).await
}

async fn list_entries_with_limit(
    client: &mut FtpClient,
    path: &str,
    config: &FtpRuntimeConfig,
    limit: usize,
) -> Result<Vec<FtpEntry>, RuntimeError> {
    let entries = client
        .list(Some(path))
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    normalize_listing_entries(entries, limit)
}

fn normalize_listing_entries(
    entries: Vec<FtpEntry>,
    max_entries: usize,
) -> Result<Vec<FtpEntry>, RuntimeError> {
    let mut normalized = Vec::new();
    for entry in entries {
        if entry.name == "." || entry.name == ".." {
            continue;
        }
        if !valid_remote_component(&entry.name) {
            return Err(RuntimeError::Transport(TransportError::FtpProtocol(
                "FTP 列表包含无效条目名称".to_owned(),
            )));
        }
        if normalized.len() >= max_entries {
            return Err(RuntimeError::Transport(TransportError::FtpProtocol(
                format!("FTP 目录条目超过上限 ({max_entries})"),
            )));
        }
        normalized.push(entry);
    }
    normalized.sort_by(|left, right| {
        let left_directory = matches!(left.kind, FtpEntryKind::Directory);
        let right_directory = matches!(right.kind, FtpEntryKind::Directory);
        right_directory
            .cmp(&left_directory)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(normalized)
}

async fn resolve_remote_path(
    client: &mut FtpClient,
    path: Option<&str>,
    config: &FtpRuntimeConfig,
) -> Result<String, RuntimeError> {
    let Some(path) = path else {
        return resolve_working_directory(client, config).await;
    };
    if path.starts_with('/') {
        return Ok(path.to_owned());
    }
    let working = resolve_working_directory(client, config).await?;
    let joined = if working == "/" {
        format!("/{path}")
    } else if path == "." {
        working
    } else {
        format!("{working}/{path}")
    };
    let resolved = normalize_remote_path(&joined, true)?;
    if !resolved.starts_with('/') {
        return Err(ftp_path_error());
    }
    Ok(resolved)
}

async fn resolve_working_directory(
    client: &mut FtpClient,
    config: &FtpRuntimeConfig,
) -> Result<String, RuntimeError> {
    let pwd = client
        .pwd()
        .await
        .map_err(|error| map_ftp_error(error, config))?;
    let normalized = normalize_remote_path(&pwd, true)?;
    if !normalized.starts_with('/') {
        return Err(RuntimeError::Transport(TransportError::FtpProtocol(
            "FTP PWD 返回的路径无效".to_owned(),
        )));
    }
    Ok(normalized)
}

fn normalize_remote_path(path: &str, allow_root: bool) -> Result<String, RuntimeError> {
    if path.is_empty()
        || path.trim().is_empty()
        || path.len() > MAX_FTP_PATH_BYTES
        || path.chars().any(char::is_control)
        || path.contains('\\')
        || path.split('/').any(|part| part == "..")
    {
        return Err(ftp_path_error());
    }
    let normalized = normalize_ftp_path(path).map_err(|_| ftp_path_error())?;
    if !allow_root && matches!(normalized.as_str(), "/" | ".") {
        return Err(ftp_path_error());
    }
    Ok(normalized)
}

fn valid_remote_component(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= MAX_FTP_PATH_BYTES
        && !name.chars().any(char::is_control)
        && !name.contains('/')
        && !name.contains('\\')
}

fn parent_remote_path(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    trimmed.rsplit_once('/').map(|(parent, _)| {
        if parent.is_empty() {
            "/".to_owned()
        } else {
            parent.to_owned()
        }
    })
}

fn join_remote_child(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{}/{}", parent.trim_end_matches('/'), name)
    }
}

fn validate_local_upload_source(
    local_path: &Path,
    max_transfer_bytes: u64,
) -> Result<PathBuf, RuntimeError> {
    let raw = local_path
        .to_str()
        .filter(|value| !value.is_empty() && !value.ends_with(['/', '\\']))
        .ok_or_else(|| RuntimeError::invalid_path(local_path, "本机上传路径无效"))?;
    let file_name = local_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| RuntimeError::invalid_path(local_path, "本机上传文件名无效"))?;
    validate_local_file_name(file_name, local_path)?;
    let metadata = fs::symlink_metadata(local_path)
        .map_err(|error| RuntimeError::io("检查 FTP 上传源文件", local_path, error))?;
    if metadata.file_type().is_symlink() {
        return Err(RuntimeError::invalid_path(
            local_path,
            "不接受符号链接作为 FTP 上传源文件",
        ));
    }
    if !metadata.is_file() {
        return Err(RuntimeError::invalid_path(
            local_path,
            "FTP 上传源路径不是普通文件",
        ));
    }
    if metadata.len() > max_transfer_bytes {
        return Err(RuntimeError::Transport(TransportError::FtpTransferTooLarge));
    }
    fs::canonicalize(raw)
        .map_err(|error| RuntimeError::io("解析 FTP 上传源文件", local_path, error))
}

fn prepare_local_download_target(
    local_path: &Path,
    policy: FtpLocalWritePolicy,
) -> Result<(PathBuf, PathBuf), RuntimeError> {
    let raw = local_path
        .to_str()
        .filter(|value| !value.is_empty() && !value.ends_with(['/', '\\']))
        .ok_or_else(|| RuntimeError::invalid_path(local_path, "本机下载路径无效"))?;
    let file_name = local_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| RuntimeError::invalid_path(local_path, "本机下载文件名无效"))?;
    validate_local_file_name(file_name, local_path)?;
    let parent_path = local_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = fs::canonicalize(parent_path)
        .map_err(|error| RuntimeError::io("解析 FTP 下载目录", parent_path, error))?;
    let parent_meta = fs::metadata(&parent)
        .map_err(|error| RuntimeError::io("检查 FTP 下载目录", &parent, error))?;
    if !parent_meta.is_dir() {
        return Err(RuntimeError::invalid_path(
            raw,
            "FTP 下载目标父路径不是目录",
        ));
    }
    let target = parent.join(file_name);
    match fs::symlink_metadata(&target) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(RuntimeError::invalid_path(
                    &target,
                    "FTP 下载目标不能是符号链接",
                ));
            }
            if metadata.is_dir() {
                return Err(RuntimeError::invalid_path(
                    &target,
                    "FTP 下载目标不能是目录",
                ));
            }
            if !metadata.is_file() {
                return Err(RuntimeError::invalid_path(
                    &target,
                    "FTP 下载目标不是普通文件",
                ));
            }
            if policy == FtpLocalWritePolicy::RefuseExisting {
                return Err(RuntimeError::InvalidArgument(format!(
                    "本机目标文件已存在，拒绝覆盖: {}",
                    target.display()
                )));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(RuntimeError::io("检查 FTP 下载目标", &target, error)),
    }
    Ok((target, parent))
}

fn validate_local_file_name(file_name: &str, path: &Path) -> Result<(), RuntimeError> {
    if file_name.is_empty()
        || file_name == "."
        || file_name == ".."
        || file_name.len() > MAX_LOCAL_FILE_NAME_BYTES
        || file_name.chars().any(char::is_control)
        || file_name.contains('/')
        || file_name.contains('\\')
    {
        return Err(RuntimeError::invalid_path(
            path,
            "本机文件名无效或包含不安全字符",
        ));
    }
    Ok(())
}

struct PartialFile {
    path: PathBuf,
    armed: bool,
}

impl PartialFile {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn partial_file_path(parent: &Path) -> PathBuf {
    let mut random = [0_u8; 8];
    let suffix = if getrandom::fill(&mut random).is_ok() {
        format!("{:016x}", u64::from_le_bytes(random))
    } else {
        let counter = PARTIAL_COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("{:x}-{counter:x}", std::process::id())
    };
    parent.join(format!(".orbitdesk-{suffix}.part"))
}

async fn create_partial_file(
    parent: &Path,
) -> Result<(tokio::fs::File, PartialFile), RuntimeError> {
    for _ in 0..PARTIAL_CREATE_ATTEMPTS {
        let path = partial_file_path(parent);
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
        {
            Ok(file) => return Ok((file, PartialFile::new(path))),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(RuntimeError::io("创建 FTP 下载临时文件", &path, error)),
        }
    }
    Err(RuntimeError::Internal(
        "无法创建唯一的 FTP 下载临时文件".to_owned(),
    ))
}

fn commit_partial_download(
    partial: &mut PartialFile,
    target: &Path,
    policy: FtpLocalWritePolicy,
) -> Result<(), RuntimeError> {
    match policy {
        FtpLocalWritePolicy::RefuseExisting => {
            match fs::hard_link(&partial.path, target) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(RuntimeError::InvalidArgument(format!(
                        "本机目标文件已存在，拒绝覆盖: {}",
                        target.display()
                    )));
                }
                Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                    if fs::symlink_metadata(target).is_ok() {
                        return Err(RuntimeError::InvalidArgument(format!(
                            "本机目标文件已存在，拒绝覆盖: {}",
                            target.display()
                        )));
                    }
                    fs::rename(&partial.path, target)
                        .map_err(|error| RuntimeError::io("提交 FTP 下载文件", target, error))?;
                    partial.disarm();
                    return Ok(());
                }
                Err(error) => {
                    return Err(RuntimeError::io("提交 FTP 下载文件", target, error));
                }
            }
            match fs::remove_file(&partial.path) {
                Ok(()) => {
                    partial.disarm();
                    Ok(())
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    partial.disarm();
                    Ok(())
                }
                Err(error) => Err(RuntimeError::io(
                    "清理 FTP 下载临时文件",
                    &partial.path,
                    error,
                )),
            }
        }
        FtpLocalWritePolicy::Overwrite => {
            if let Ok(metadata) = fs::symlink_metadata(target) {
                if metadata.file_type().is_symlink() || metadata.is_dir() {
                    return Err(RuntimeError::invalid_path(
                        target,
                        "FTP 下载目标不能是目录或符号链接",
                    ));
                }
                #[cfg(windows)]
                fs::remove_file(target)
                    .map_err(|error| RuntimeError::io("替换本机 FTP 下载文件", target, error))?;
            }
            fs::rename(&partial.path, target)
                .map_err(|error| RuntimeError::io("提交 FTP 下载文件", target, error))?;
            partial.disarm();
            Ok(())
        }
    }
}

async fn close_client(mut client: FtpClient) {
    let _ = tokio::time::timeout(FTP_CLOSE_TIMEOUT, client.close()).await;
}

async fn cleanup_failed_upload(
    client: &mut FtpClient,
    config: &FtpRuntimeConfig,
    remote_path: &str,
    error: &TransportError,
) {
    let data_completion_failed = matches!(
        error,
        TransportError::FtpServer {
            code: 425 | 426 | 451 | 452 | 552
        }
    );
    if client.is_closed() || config.cancel.is_cancelled() || !data_completion_failed {
        return;
    }
    let _ = tokio::time::timeout(FTP_CLOSE_TIMEOUT, client.dele(remote_path)).await;
}

async fn finish_client<T>(
    client: FtpClient,
    outcome: Result<T, RuntimeError>,
) -> Result<T, RuntimeError> {
    if outcome.is_ok() {
        close_client(client).await;
    } else {
        drop(client);
    }
    outcome
}

fn map_ftp_error(error: TransportError, config: &FtpRuntimeConfig) -> RuntimeError {
    RuntimeError::Transport(redact_ftp_error(
        error,
        config.password.expose(),
        &config.username,
    ))
}

fn redact_ftp_error(error: TransportError, password: &str, username: &str) -> TransportError {
    let secrets = [password, username];
    match error {
        TransportError::FtpProtocol(mut message) => {
            redact_message(&mut message, &secrets);
            TransportError::FtpProtocol(message)
        }
        TransportError::FtpInvalidConfig(mut message) => {
            redact_message(&mut message, &secrets);
            TransportError::FtpInvalidConfig(message)
        }
        TransportError::FtpIo(mut message) => {
            redact_message(&mut message, &secrets);
            TransportError::FtpIo(message)
        }
        other => other,
    }
}

fn redact_message(message: &mut String, secrets: &[&str]) {
    for secret in secrets {
        if !secret.is_empty() {
            *message = message.replace(secret, "[REDACTED]");
        }
    }
}

fn run_blocking<T, F>(future: F) -> Result<T, RuntimeError>
where
    T: Send + 'static,
    F: Future<Output = Result<T, RuntimeError>> + Send + 'static,
{
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    browser_runtime()?.spawn(async move {
        let result = future.await;
        let _ = sender.send(result);
    });
    receiver
        .recv()
        .map_err(|_| RuntimeError::Internal("FTP 后台任务意外终止".to_owned()))?
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use orbit_domain::{
        Machine, MachineId, MachineInput, MachineProtocol, MachineStatus, MachineStatusReport,
        SecretString,
    };
    use orbit_transport::HostKeyProbe;
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};
    use tokio::net::tcp::OwnedWriteHalf;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::Notify;
    use tokio::task::JoinSet;
    use tokio::time::sleep;

    use super::*;
    use crate::runtime::{NativeRuntime, RuntimePaths};

    #[derive(Clone)]
    struct MockBehavior {
        username: String,
        password: String,
        fail_retr_completion: bool,
        fail_stor_completion: bool,
        retr_chunk_delay: Duration,
        retr_chunk_size: usize,
        retr_started: Option<Arc<Notify>>,
    }

    impl Default for MockBehavior {
        fn default() -> Self {
            Self {
                username: "alice".to_owned(),
                password: "super-secret-password".to_owned(),
                fail_retr_completion: false,
                fail_stor_completion: false,
                retr_chunk_delay: Duration::ZERO,
                retr_chunk_size: 32 * 1024,
                retr_started: None,
            }
        }
    }

    #[derive(Default)]
    struct MockFs {
        files: HashMap<String, Vec<u8>>,
        dirs: HashSet<String>,
        modified: HashMap<String, String>,
    }

    struct MockFtpServer {
        address: SocketAddr,
        state: Arc<Mutex<MockFs>>,
        commands: Arc<Mutex<Vec<String>>>,
        cancel: CancellationToken,
    }

    impl Drop for MockFtpServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    impl MockFtpServer {
        async fn start(behavior: MockBehavior) -> Self {
            let state = Arc::new(Mutex::new(MockFs::default()));
            state.lock().expect("mock fs").dirs.insert("/".to_owned());
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind mock ftp");
            let address = listener.local_addr().expect("mock ftp address");
            let commands = Arc::new(Mutex::new(Vec::new()));
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let task_state = Arc::clone(&state);
            let task_commands = Arc::clone(&commands);
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = listener.accept() => match accepted {
                            Ok((socket, _)) => {
                                let state = Arc::clone(&task_state);
                                let commands = Arc::clone(&task_commands);
                                let behavior = behavior.clone();
                                tasks.spawn(async move {
                                    let _ = handle_ftp_connection(socket, state, behavior, commands).await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
            });
            Self {
                address,
                state,
                commands,
                cancel,
            }
        }

        fn seed_dir(&self, path: &str) {
            let path = normalize_ftp_path(path).expect("valid path");
            ensure_dir(&mut self.state.lock().expect("mock fs"), &path);
        }

        fn seed_file(&self, path: &str, data: &[u8]) {
            let path = normalize_ftp_path(path).expect("valid path");
            let mut state = self.state.lock().expect("mock fs");
            if let Some((parent, _)) = path.rsplit_once('/') {
                ensure_dir(&mut state, if parent.is_empty() { "/" } else { parent });
            }
            state.files.insert(path.clone(), data.to_vec());
            state.modified.insert(path, "20240102030405".to_owned());
        }

        fn file(&self, path: &str) -> Option<Vec<u8>> {
            self.state
                .lock()
                .expect("mock fs")
                .files
                .get(&normalize_ftp_path(path).expect("path"))
                .cloned()
        }

        fn has_dir(&self, path: &str) -> bool {
            self.state
                .lock()
                .expect("mock fs")
                .dirs
                .contains(&normalize_ftp_path(path).expect("path"))
        }

        fn command_lines(&self) -> Vec<String> {
            self.commands.lock().expect("commands").clone()
        }
    }

    fn ensure_dir(state: &mut MockFs, path: &str) {
        if path.is_empty() || path == "/" {
            state.dirs.insert("/".to_owned());
            return;
        }
        let normalized = normalize_ftp_path(path).unwrap_or_else(|_| "/".to_owned());
        let mut current = String::new();
        for component in normalized.trim_start_matches('/').split('/') {
            if component.is_empty() {
                continue;
            }
            current.push('/');
            current.push_str(component);
            state.dirs.insert(current.clone());
        }
    }

    async fn send_reply(writer: &mut OwnedWriteHalf, code: u16, message: &str) -> io::Result<()> {
        writer
            .write_all(format!("{code} {message}\r\n").as_bytes())
            .await
    }

    async fn handle_ftp_connection(
        socket: TcpStream,
        state: Arc<Mutex<MockFs>>,
        behavior: MockBehavior,
        commands: Arc<Mutex<Vec<String>>>,
    ) -> io::Result<()> {
        let (reader, mut writer) = socket.into_split();
        let mut reader = BufReader::new(reader);
        send_reply(&mut writer, 220, "OrbitDesk mock FTP ready").await?;
        let mut pending_user: Option<String> = None;
        let mut pending_rename: Option<String> = None;
        let mut data_listener: Option<TcpListener> = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).await? == 0 {
                break;
            }
            let line = line.trim_end_matches(['\r', '\n']).to_owned();
            let (command, argument) = line
                .split_once(' ')
                .map_or((line.as_str(), ""), |(command, argument)| {
                    (command, argument)
                });
            let upper = command.to_ascii_uppercase();
            let recorded = if upper == "PASS" {
                "PASS [REDACTED]".to_owned()
            } else {
                line.clone()
            };
            commands.lock().expect("commands").push(recorded);
            match upper.as_str() {
                "USER" => {
                    if argument == behavior.username {
                        pending_user = Some(argument.to_owned());
                        send_reply(&mut writer, 331, "Password required").await?;
                    } else {
                        send_reply(&mut writer, 530, "Login incorrect").await?;
                    }
                }
                "PASS" => {
                    if pending_user.as_deref() == Some(behavior.username.as_str())
                        && argument == behavior.password
                    {
                        send_reply(&mut writer, 230, "Login successful").await?;
                    } else {
                        send_reply(&mut writer, 530, "Login incorrect").await?;
                    }
                }
                "FEAT" => {
                    writer
                        .write_all(b"211-Features:\r\n MLSD\r\n EPSV\r\n SIZE\r\n211 End\r\n")
                        .await?;
                }
                "TYPE" => send_reply(&mut writer, 200, "Type set").await?,
                "NOOP" => send_reply(&mut writer, 200, "OK").await?,
                "ABOR" => send_reply(&mut writer, 226, "Abort successful").await?,
                "PWD" => send_reply(&mut writer, 257, "\"/\" is current directory").await?,
                "EPSV" => {
                    let listener = TcpListener::bind("127.0.0.1:0").await?;
                    let port = listener.local_addr()?.port();
                    data_listener = Some(listener);
                    send_reply(
                        &mut writer,
                        229,
                        &format!("Entering Extended Passive Mode (|||{port}|)"),
                    )
                    .await?;
                }
                "PASV" => {
                    let listener = TcpListener::bind("127.0.0.1:0").await?;
                    let port = listener.local_addr()?.port();
                    let high = port / 256;
                    let low = port % 256;
                    data_listener = Some(listener);
                    send_reply(
                        &mut writer,
                        227,
                        &format!("Entering Passive Mode (127,0,0,1,{high},{low})"),
                    )
                    .await?;
                }
                "MLSD" | "LIST" => {
                    let (Some(listener), Ok(path)) = (
                        data_listener.take(),
                        normalize_ftp_path(if argument.is_empty() { "/" } else { argument }),
                    ) else {
                        send_reply(&mut writer, 425, "Data connection unavailable").await?;
                        continue;
                    };
                    send_reply(&mut writer, 150, "Opening data connection").await?;
                    let Ok(Ok((mut data, _))) =
                        tokio::time::timeout(Duration::from_secs(2), listener.accept()).await
                    else {
                        send_reply(&mut writer, 425, "Data connection failed").await?;
                        continue;
                    };
                    let listing = build_listing(&state.lock().expect("mock fs"), &path);
                    data.write_all(listing.as_bytes()).await?;
                    data.shutdown().await?;
                    send_reply(&mut writer, 226, "Transfer complete").await?;
                }
                "RETR" => {
                    let (Some(listener), Ok(path)) =
                        (data_listener.take(), normalize_ftp_path(argument))
                    else {
                        send_reply(&mut writer, 425, "Data connection unavailable").await?;
                        continue;
                    };
                    let content = state.lock().expect("mock fs").files.get(&path).cloned();
                    let Some(content) = content else {
                        send_reply(&mut writer, 550, "File unavailable").await?;
                        continue;
                    };
                    send_reply(&mut writer, 150, "Opening data connection").await?;
                    let Ok(Ok((mut data, _))) =
                        tokio::time::timeout(Duration::from_secs(2), listener.accept()).await
                    else {
                        send_reply(&mut writer, 425, "Data connection failed").await?;
                        continue;
                    };
                    if let Some(notify) = &behavior.retr_started {
                        notify.notify_one();
                    }
                    let chunk_size = behavior.retr_chunk_size.max(1);
                    let mut write_failed = false;
                    for chunk in content.chunks(chunk_size) {
                        if !behavior.retr_chunk_delay.is_zero() {
                            sleep(behavior.retr_chunk_delay).await;
                        }
                        if data.write_all(chunk).await.is_err() {
                            write_failed = true;
                            break;
                        }
                    }
                    let _ = data.shutdown().await;
                    if write_failed {
                        return Ok(());
                    }
                    if behavior.fail_retr_completion {
                        send_reply(&mut writer, 426, "Transfer aborted").await?;
                    } else {
                        send_reply(&mut writer, 226, "Transfer complete").await?;
                    }
                }
                "STOR" => {
                    let (Some(listener), Ok(path)) =
                        (data_listener.take(), normalize_ftp_path(argument))
                    else {
                        send_reply(&mut writer, 425, "Data connection unavailable").await?;
                        continue;
                    };
                    if path == "/" {
                        send_reply(&mut writer, 550, "Invalid path").await?;
                        continue;
                    }
                    send_reply(&mut writer, 150, "Opening data connection").await?;
                    let Ok(Ok((mut data, _))) =
                        tokio::time::timeout(Duration::from_secs(2), listener.accept()).await
                    else {
                        send_reply(&mut writer, 425, "Data connection failed").await?;
                        continue;
                    };
                    let mut content = Vec::new();
                    data.read_to_end(&mut content).await?;
                    if behavior.fail_stor_completion {
                        send_reply(&mut writer, 426, "Transfer aborted").await?;
                    } else {
                        let parent_available = {
                            let fs = state.lock().expect("mock fs");
                            parent_remote_path(&path).is_none_or(|parent| fs.dirs.contains(&parent))
                        };
                        if !parent_available {
                            send_reply(&mut writer, 550, "Parent unavailable").await?;
                            continue;
                        }
                        {
                            let mut fs = state.lock().expect("mock fs");
                            fs.files.insert(path.clone(), content);
                            fs.modified.insert(path, "20240102030405".to_owned());
                        }
                        send_reply(&mut writer, 226, "Transfer complete").await?;
                    }
                }
                "MKD" => match normalize_ftp_path(argument) {
                    Ok(path) if path != "/" => {
                        let created = {
                            let mut fs = state.lock().expect("mock fs");
                            let exists = fs.dirs.contains(&path) || fs.files.contains_key(&path);
                            let parent_exists = parent_remote_path(&path)
                                .is_some_and(|parent| fs.dirs.contains(&parent));
                            if !exists && parent_exists {
                                fs.dirs.insert(path.clone());
                                true
                            } else {
                                false
                            }
                        };
                        if created {
                            send_reply(&mut writer, 257, &format!("\"{path}\" created")).await?;
                        } else {
                            send_reply(&mut writer, 550, "Cannot create directory").await?;
                        }
                    }
                    _ => send_reply(&mut writer, 550, "Invalid path").await?,
                },
                "RMD" => match normalize_ftp_path(argument) {
                    Ok(path) if path != "/" => {
                        let removed = {
                            let mut fs = state.lock().expect("mock fs");
                            let prefix = format!("{path}/");
                            let nonempty = fs.files.keys().any(|item| item.starts_with(&prefix))
                                || fs
                                    .dirs
                                    .iter()
                                    .any(|item| item != &path && item.starts_with(&prefix));
                            if fs.dirs.contains(&path) && !nonempty {
                                fs.dirs.remove(&path);
                                true
                            } else {
                                false
                            }
                        };
                        if removed {
                            send_reply(&mut writer, 250, "Directory removed").await?;
                        } else {
                            send_reply(&mut writer, 550, "Directory not empty").await?;
                        }
                    }
                    _ => send_reply(&mut writer, 550, "Invalid path").await?,
                },
                "DELE" => match normalize_ftp_path(argument) {
                    Ok(path) if state.lock().expect("mock fs").files.remove(&path).is_some() => {
                        send_reply(&mut writer, 250, "File removed").await?;
                    }
                    _ => send_reply(&mut writer, 550, "File unavailable").await?,
                },
                "RNFR" => match normalize_ftp_path(argument) {
                    Ok(path) => {
                        let ready = {
                            let fs = state.lock().expect("mock fs");
                            path != "/" && (fs.files.contains_key(&path) || fs.dirs.contains(&path))
                        };
                        if ready {
                            pending_rename = Some(path);
                            send_reply(&mut writer, 350, "Ready for RNTO").await?;
                        } else {
                            send_reply(&mut writer, 550, "Source unavailable").await?;
                        }
                    }
                    _ => send_reply(&mut writer, 550, "Invalid path").await?,
                },
                "RNTO" => match (pending_rename.take(), normalize_ftp_path(argument)) {
                    (Some(from), Ok(to)) if to != "/" => {
                        let outcome = {
                            let mut fs = state.lock().expect("mock fs");
                            if fs.files.contains_key(&to) || fs.dirs.contains(&to) {
                                1
                            } else if let Some(content) = fs.files.remove(&from) {
                                fs.files.insert(to, content);
                                0
                            } else {
                                2
                            }
                        };
                        match outcome {
                            0 => send_reply(&mut writer, 250, "Rename successful").await?,
                            1 => send_reply(&mut writer, 550, "Target exists").await?,
                            _ => send_reply(&mut writer, 550, "Source unavailable").await?,
                        }
                    }
                    _ => send_reply(&mut writer, 550, "Rename failed").await?,
                },
                "QUIT" => {
                    send_reply(&mut writer, 221, "Goodbye").await?;
                    break;
                }
                _ => send_reply(&mut writer, 502, "Command not implemented").await?,
            }
        }
        Ok(())
    }

    fn build_listing(state: &MockFs, path: &str) -> String {
        let mut output = String::new();
        output.push_str("type=cdir;modify=20240102030405; .\r\n");
        output.push_str("type=pdir;modify=20240102030405; ..\r\n");
        for directory in &state.dirs {
            if directory == "/" || directory == path {
                continue;
            }
            if parent_remote_path(directory).as_deref() == Some(path) {
                let name = directory.rsplit('/').next().unwrap_or(directory);
                output.push_str(&format!("type=dir;modify=20240102030405; {name}\r\n"));
            }
        }
        for (file, content) in &state.files {
            if parent_remote_path(file).as_deref() == Some(path) {
                let name = file.rsplit('/').next().unwrap_or(file);
                let modified = state
                    .modified
                    .get(file)
                    .map(String::as_str)
                    .unwrap_or("20240102030405");
                output.push_str(&format!(
                    "type=file;size={};modify={modified}; {name}\r\n",
                    content.len()
                ));
            }
        }
        output
    }

    fn test_config(server: &MockFtpServer) -> FtpRuntimeConfig {
        FtpRuntimeConfig::new(
            "127.0.0.1",
            server.address.port(),
            "alice",
            "super-secret-password",
        )
        .with_timeouts(
            Duration::from_secs(2),
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
    }

    fn part_files(directory: &Path) -> Vec<PathBuf> {
        fs::read_dir(directory)
            .expect("read temp dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".part"))
            })
            .collect()
    }

    fn assert_ftp_invalid_config(config: FtpRuntimeConfig) {
        let error = config.validate().expect_err("config must fail validation");
        assert_eq!(error.code(), "FTP_INVALID_CONFIG");
        assert!(error.to_string().contains("FTP 配置无效"));
        assert!(error.to_string().contains("FTP"));
    }

    #[test]
    fn ftp_config_validation_and_debug_redact_credentials() {
        let cancel = CancellationToken::new();
        let config = FtpRuntimeConfig::new("127.0.0.1", 2121, "alice", "super-secret-password")
            .with_explicit_tls()
            .with_max_entries(128)
            .with_max_transfer_bytes(4096)
            .with_timeout(Duration::from_secs(5))
            .with_cancel(cancel);
        assert_eq!(config.security, FtpSecurity::ExplicitTls);
        assert!(!config.is_plaintext());
        assert_eq!(config.max_entries, 128);
        assert_eq!(config.max_transfer_bytes, 4096);
        assert_eq!(config.connect_timeout, Duration::from_secs(5));
        config.validate().expect("valid config");
        let debug = format!("{config:?}");
        assert!(debug.contains("127.0.0.1"));
        assert!(debug.contains("ExplicitTls"));
        assert!(!debug.contains("alice"));
        assert!(!debug.contains("super-secret-password"));
        assert!(!debug.contains("cancel"));

        for invalid in [
            FtpRuntimeConfig::new("", 21, "alice", "secret"),
            FtpRuntimeConfig::new(" bad host ", 21, "alice", "secret"),
            FtpRuntimeConfig::new("127.0.0.1", 0, "alice", "secret"),
            FtpRuntimeConfig::new("127.0.0.1", 21, "", "secret"),
            FtpRuntimeConfig::new("127.0.0.1", 21, "   ", "secret"),
            FtpRuntimeConfig::new("127.0.0.1", 21, "bad\nuser", "secret"),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", ""),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "bad\rpass"),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "p".repeat(513)),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "secret").with_timeout(Duration::ZERO),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "secret")
                .with_timeout(Duration::from_nanos(1)),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "secret")
                .with_timeout(Duration::from_secs(3_601)),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "secret").with_max_entries(0),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "secret")
                .with_max_entries(MAX_FTP_DIRECTORY_ENTRIES + 1),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "secret").with_max_transfer_bytes(0),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "secret")
                .with_extra_root_certificate(Vec::new()),
            FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "secret")
                .with_extra_root_certificate(vec![0_u8; 64 * 1024 + 1]),
        ] {
            assert_ftp_invalid_config(invalid);
        }
        let unsupported = FtpRuntimeConfig::new("127.0.0.1", 21, "alice", "secret")
            .with_passive(false)
            .validate()
            .expect_err("active mode is unsupported");
        assert_eq!(unsupported.code(), "FTP_MODE_UNSUPPORTED");
        assert!(unsupported.to_string().contains("被动模式"));
    }

    #[test]
    fn ftp_config_from_machine_uses_ftp_default_port_without_mutating_machine() {
        let machine = Machine::create(
            MachineId::parse("ftp-node").expect("machine id"),
            MachineInput {
                host: Some("ftp.internal".to_owned()),
                port: Some(22),
                user: Some("alice".to_owned()),
                auth_value: Some(SecretString::from("machine-secret")),
                ..MachineInput::default()
            },
            1,
        )
        .expect("machine");
        let original = machine.clone();
        let config = FtpRuntimeConfig::from_machine(&machine, None).expect("config");
        assert_eq!(config.host, "ftp.internal");
        assert_eq!(config.port, DEFAULT_FTP_PORT);
        assert_eq!(config.username, "alice");
        assert_eq!(config.password.expose(), "machine-secret");
        assert_eq!(machine, original);
        assert!(!format!("{config:?}").contains("machine-secret"));

        let overridden =
            FtpRuntimeConfig::from_machine(&machine, Some(2121)).expect("override config");
        assert_eq!(overridden.port, 2121);
        assert_eq!(machine, original);

        let empty_password = Machine::create(
            MachineId::parse("key-node").expect("machine id"),
            MachineInput {
                host: Some("ftp.internal".to_owned()),
                user: Some("alice".to_owned()),
                auth_method: Some("agent".to_owned()),
                ..MachineInput::default()
            },
            1,
        )
        .expect("machine");
        let error =
            FtpRuntimeConfig::from_machine(&empty_password, None).expect_err("empty password");
        assert_eq!(error.code(), "FTP_INVALID_CONFIG");
    }

    #[tokio::test]
    async fn ftp_remote_paths_are_normalized_and_mutations_reject_root_and_traversal() {
        assert_eq!(
            normalize_remote_path("/pub//./file.txt", false).expect("path"),
            "/pub/file.txt"
        );
        assert_eq!(
            normalize_remote_path("pub/./a", false).expect("path"),
            "pub/a"
        );
        assert_eq!(normalize_remote_path("/", true).expect("root list"), "/");
        for invalid in [
            "",
            "   ",
            "..",
            "a/../b",
            "../secret",
            "/a\\b",
            "/a\nb",
            &"a".repeat(MAX_FTP_PATH_BYTES + 1),
        ] {
            let error = normalize_remote_path(invalid, false).expect_err("invalid path");
            assert_eq!(error.code(), "FTP_INVALID_PATH", "{invalid:?}");
            assert!(error.to_string().contains("FTP 路径无效"));
        }
        let config = FtpRuntimeConfig::default();
        for error in [
            ftp_make_directory_blocking(&config, "/").expect_err("mkdir root"),
            ftp_remove_entry_blocking(&config, "/", true).expect_err("remove root"),
            ftp_rename_entry_blocking(&config, "/", "/moved").expect_err("rename root"),
            ftp_rename_entry_blocking(&config, "/a", "/").expect_err("rename to root"),
        ] {
            assert_eq!(error.code(), "FTP_INVALID_PATH");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ftp_connection_test_listing_sorting_and_blocking_wrapper() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_file("/pub/zeta.txt", b"z");
        server.seed_file("/pub/Alpha.txt", b"a");
        server.seed_dir("/pub/BetaDir");
        server.seed_dir("/pub/adir");
        let config = test_config(&server);

        let connection = ftp_test_connection(&config).await.expect("connection test");
        assert_eq!(connection.host, "127.0.0.1");
        assert_eq!(connection.port, server.address.port());
        assert_eq!(connection.security, FtpSecurity::Plain);
        assert!(connection.plaintext);
        assert!(connection.features.iter().any(|feature| feature == "MLSD"));
        assert!(connection.features.iter().any(|feature| feature == "EPSV"));
        assert!(!format!("{connection:?}").contains("super-secret-password"));

        let listing = ftp_list_directory(&config, Some("/pub//./"))
            .await
            .expect("listing");
        assert_eq!(listing.path, "/pub");
        assert_eq!(listing.parent.as_deref(), Some("/"));
        let names: Vec<&str> = listing
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec!["adir", "BetaDir", "Alpha.txt", "zeta.txt"]);
        assert!(
            listing
                .entries
                .iter()
                .filter(|entry| matches!(entry.kind, FtpEntryKind::Directory))
                .all(|entry| !entry.name.starts_with('.'))
        );

        let root = ftp_list_directory(&config, None).await.expect("root list");
        assert_eq!(root.path, "/");
        assert_eq!(root.parent, None);

        let blocking = tokio::task::spawn_blocking({
            let config = config.clone();
            move || ftp_test_connection_blocking(&config)
        })
        .await
        .expect("join blocking")
        .expect("blocking connection");
        assert!(blocking.plaintext);
    }

    #[tokio::test]
    async fn ftp_listing_enforces_entry_limit_and_rejects_oversized_servers() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_file("/one.txt", b"1");
        server.seed_file("/two.txt", b"2");
        server.seed_file("/three.txt", b"3");
        let config = test_config(&server).with_max_entries(2);
        let error = ftp_list_directory(&config, Some("/"))
            .await
            .expect_err("entry limit");
        assert_eq!(error.code(), "FTP_PROTOCOL_ERROR");
        assert!(error.to_string().contains("目录条目超过上限"));
    }

    #[tokio::test]
    async fn ftp_read_file_resolves_relative_paths_and_enforces_transfer_limit() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_file("/pub/small.txt", b"small-data");
        server.seed_file("/pub/large.txt", b"01234567890");
        let config = test_config(&server).with_max_transfer_bytes(10);
        let file = ftp_read_file(&config, "pub/small.txt")
            .await
            .expect("small read");
        assert_eq!(file.path, "/pub/small.txt");
        assert_eq!(file.bytes, b"small-data");

        let error = ftp_read_file(&config, "/pub/large.txt")
            .await
            .expect_err("large read");
        assert_eq!(error.code(), "FTP_TRANSFER_TOO_LARGE");
    }

    #[tokio::test]
    async fn ftp_download_is_atomic_and_cleans_partial_file_on_failure() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_file("/pub/report.bin", b"download-body");
        let config = test_config(&server);
        let temp = tempfile::tempdir().expect("tempdir");
        let destination = temp.path().join("report.bin");
        let downloaded = ftp_download_file(
            &config,
            "/pub/report.bin",
            &destination,
            FtpLocalWritePolicy::RefuseExisting,
        )
        .await
        .expect("download");
        assert_eq!(downloaded.remote_path, "/pub/report.bin");
        assert_eq!(downloaded.bytes, 13);
        assert_eq!(
            fs::read(&downloaded.local_path).expect("read"),
            b"download-body"
        );
        assert!(part_files(temp.path()).is_empty());

        let failing = MockFtpServer::start(MockBehavior {
            fail_retr_completion: true,
            ..MockBehavior::default()
        })
        .await;
        failing.seed_file("/pub/partial.bin", b"partial-content");
        let failing_config = test_config(&failing);
        let failed_destination = temp.path().join("partial.bin");
        let error = ftp_download_file(
            &failing_config,
            "/pub/partial.bin",
            &failed_destination,
            FtpLocalWritePolicy::RefuseExisting,
        )
        .await
        .expect_err("failed download");
        assert_eq!(error.code(), "FTP_SERVER_ERROR");
        assert!(!failed_destination.exists());
        assert!(part_files(temp.path()).is_empty());

        let preserved_destination = temp.path().join("preserved.bin");
        fs::write(&preserved_destination, b"original-content").expect("write preserved");
        let error = ftp_download_file(
            &failing_config,
            "/pub/partial.bin",
            &preserved_destination,
            FtpLocalWritePolicy::Overwrite,
        )
        .await
        .expect_err("failed overwrite");
        assert_eq!(error.code(), "FTP_SERVER_ERROR");
        assert_eq!(
            fs::read(&preserved_destination).expect("preserved content"),
            b"original-content"
        );
        assert!(part_files(temp.path()).is_empty());
    }

    #[tokio::test]
    async fn ftp_download_refuses_existing_targets_and_supports_explicit_overwrite() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_file("/pub/report.bin", b"new-content");
        let config = test_config(&server);
        let temp = tempfile::tempdir().expect("tempdir");
        let destination = temp.path().join("report.bin");
        fs::write(&destination, b"old-content").expect("write old");

        let error = ftp_download_file(
            &config,
            "/pub/report.bin",
            &destination,
            FtpLocalWritePolicy::RefuseExisting,
        )
        .await
        .expect_err("existing target");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert!(error.to_string().contains("拒绝覆盖"));
        assert_eq!(fs::read(&destination).expect("old content"), b"old-content");
        assert!(
            !server
                .command_lines()
                .iter()
                .any(|command| command.starts_with("RETR "))
        );

        let downloaded = ftp_download_file(
            &config,
            "/pub/report.bin",
            &destination,
            FtpLocalWritePolicy::Overwrite,
        )
        .await
        .expect("overwrite");
        assert_eq!(downloaded.bytes, 11);
        assert_eq!(fs::read(&destination).expect("new content"), b"new-content");
        assert!(part_files(temp.path()).is_empty());

        let directory = temp.path().join("target-dir");
        fs::create_dir(&directory).expect("dir");
        let error = ftp_download_file(
            &config,
            "/pub/report.bin",
            &directory,
            FtpLocalWritePolicy::Overwrite,
        )
        .await
        .expect_err("directory target");
        assert_eq!(error.code(), "RUNTIME_INVALID_PATH");

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let other = temp.path().join("other.txt");
            fs::write(&other, b"other").expect("other");
            let link = temp.path().join("link.txt");
            symlink(&other, &link).expect("symlink");
            let error = ftp_download_file(
                &config,
                "/pub/report.bin",
                &link,
                FtpLocalWritePolicy::Overwrite,
            )
            .await
            .expect_err("symlink target");
            assert_eq!(error.code(), "RUNTIME_INVALID_PATH");
            assert_eq!(fs::read(&other).expect("other unchanged"), b"other");
        }
    }

    #[tokio::test]
    async fn ftp_upload_streams_local_files_and_rejects_unsafe_inputs() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_dir("/pub");
        let config = test_config(&server);
        let temp = tempfile::tempdir().expect("tempdir");
        let source = temp.path().join("hello world.txt");
        fs::write(&source, b"upload-payload").expect("source");
        let uploaded = ftp_upload_file(&config, &source, "pub/hello world.txt")
            .await
            .expect("upload");
        assert_eq!(uploaded.remote_path, "/pub/hello world.txt");
        assert_eq!(uploaded.bytes, 14);
        assert_eq!(
            server.file("/pub/hello world.txt").as_deref(),
            Some(b"upload-payload".as_slice())
        );

        let root_error = ftp_upload_file(&config, &source, "/")
            .await
            .expect_err("upload root");
        assert_eq!(root_error.code(), "FTP_INVALID_PATH");
        let trailing_slash = ftp_upload_file(&config, &source, "/pub/")
            .await
            .expect_err("upload directory path");
        assert_eq!(trailing_slash.code(), "FTP_INVALID_PATH");
        let read_trailing_slash = ftp_read_file(&config, "/pub/")
            .await
            .expect_err("read directory path");
        assert_eq!(read_trailing_slash.code(), "FTP_INVALID_PATH");

        let limited_config = test_config(&server).with_max_transfer_bytes(4);
        let too_big = ftp_upload_file(&limited_config, &source, "/pub/too-big.txt")
            .await
            .expect_err("size limit");
        assert_eq!(too_big.code(), "FTP_TRANSFER_TOO_LARGE");
        assert!(server.file("/pub/too-big.txt").is_none());
        assert!(
            !server
                .command_lines()
                .iter()
                .any(|command| command == "STOR /pub/too-big.txt")
        );

        #[cfg(unix)]
        {
            let unsafe_name = temp.path().join("bad\nname.txt");
            fs::write(&unsafe_name, b"x").expect("unsafe source");
            let error = ftp_upload_file(&config, &unsafe_name, "/pub/bad.txt")
                .await
                .expect_err("unsafe local filename");
            assert_eq!(error.code(), "RUNTIME_INVALID_PATH");

            use std::os::unix::fs::symlink;
            let link = temp.path().join("link.txt");
            symlink(&source, &link).expect("symlink");
            let error = ftp_upload_file(&config, &link, "/pub/link.txt")
                .await
                .expect_err("symlink source");
            assert_eq!(error.code(), "RUNTIME_INVALID_PATH");
        }
    }

    #[tokio::test]
    async fn ftp_failed_upload_cleans_up_remote_partial() {
        let server = MockFtpServer::start(MockBehavior {
            fail_stor_completion: true,
            ..MockBehavior::default()
        })
        .await;
        server.seed_dir("/pub");
        let temp = tempfile::tempdir().expect("tempdir");
        let source = temp.path().join("upload.bin");
        fs::write(&source, b"contents").expect("source");
        let error = ftp_upload_file(&test_config(&server), &source, "/pub/upload.bin")
            .await
            .expect_err("failed upload");
        assert_eq!(error.code(), "FTP_SERVER_ERROR");
        assert!(server.file("/pub/upload.bin").is_none());
        let commands = server.command_lines();
        assert!(
            commands
                .iter()
                .any(|command| command == "DELE /pub/upload.bin"),
            "{commands:?}"
        );
    }

    #[tokio::test]
    async fn ftp_mkdir_rename_and_remove_file_end_to_end() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_dir("/pub");
        server.seed_file("/pub/original.txt", b"move-me");
        let config = test_config(&server);
        assert_eq!(
            ftp_make_directory(&config, "/pub/newdir")
                .await
                .expect("mkdir"),
            "/pub/newdir"
        );
        assert!(server.has_dir("/pub/newdir"));
        assert_eq!(
            ftp_rename_entry(&config, "/pub/original.txt", "/pub/renamed.txt")
                .await
                .expect("rename"),
            "/pub/renamed.txt"
        );
        assert!(server.file("/pub/original.txt").is_none());
        assert_eq!(
            server.file("/pub/renamed.txt").as_deref(),
            Some(b"move-me".as_slice())
        );
        let removal = ftp_remove_entry(&config, "/pub/renamed.txt", false)
            .await
            .expect("remove file");
        assert_eq!(removal.removed_files, 1);
        assert_eq!(removal.removed_directories, 0);
        assert!(server.file("/pub/renamed.txt").is_none());

        let empty_removal = ftp_remove_entry(&config, "/pub/newdir", false)
            .await
            .expect("remove empty dir");
        assert_eq!(empty_removal.removed_directories, 1);
        assert!(!server.has_dir("/pub/newdir"));
    }

    #[tokio::test]
    async fn ftp_non_empty_directory_requires_explicit_recursive_confirmation() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_file("/tree/root.txt", b"root");
        server.seed_file("/tree/sub/nested.txt", b"nested");
        let config = test_config(&server);
        let error = ftp_remove_entry(&config, "/tree", false)
            .await
            .expect_err("recursive confirmation required");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert!(error.to_string().contains("recursive"));
        assert!(server.file("/tree/root.txt").is_some());
        assert!(server.file("/tree/sub/nested.txt").is_some());

        let removal = ftp_remove_entry(&config, "/tree", true)
            .await
            .expect("recursive remove");
        assert_eq!(removal.removed_files, 2);
        assert_eq!(removal.removed_directories, 2);
        assert!(removal.recursive);
        assert!(server.file("/tree/root.txt").is_none());
        assert!(server.file("/tree/sub/nested.txt").is_none());
        assert!(!server.has_dir("/tree/sub"));
        assert!(!server.has_dir("/tree"));
    }

    #[tokio::test]
    async fn ftp_recursive_remove_respects_entry_budget() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_file("/tree/a.txt", b"a");
        server.seed_file("/tree/b.txt", b"b");
        let config = test_config(&server).with_max_entries(1);
        let error = ftp_remove_entry(&config, "/tree", true)
            .await
            .expect_err("delete budget");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert!(error.to_string().contains("上限"));
        assert!(server.file("/tree/a.txt").is_some());
        assert!(server.file("/tree/b.txt").is_some());
    }

    #[tokio::test]
    async fn ftp_authentication_tls_and_error_text_never_expose_credentials() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        let wrong = FtpRuntimeConfig::new(
            "127.0.0.1",
            server.address.port(),
            "alice",
            "wrong-super-secret",
        )
        .with_timeouts(
            Duration::from_secs(2),
            Duration::from_secs(2),
            Duration::from_secs(2),
        );
        let error = ftp_test_connection(&wrong)
            .await
            .expect_err("wrong password");
        assert_eq!(error.code(), "FTP_AUTH_FAILED");
        let message = format!("{error} {error:?}");
        assert!(!message.contains("wrong-super-secret"));
        assert!(!format!("{wrong:?}").contains("wrong-super-secret"));
        let commands = server.command_lines();
        assert!(commands.iter().any(|command| command == "PASS [REDACTED]"));
        assert!(
            !commands
                .iter()
                .any(|command| command.contains("wrong-super-secret"))
        );

        let tls = test_config(&server).with_explicit_tls();
        let error = ftp_test_connection(&tls)
            .await
            .expect_err("plaintext server must reject explicit tls");
        assert_eq!(error.code(), "FTP_TLS_REQUIRED");
        assert!(!format!("{error} {tls:?}").contains("super-secret-password"));

        let redacted = redact_ftp_error(
            TransportError::FtpIo("echoed super-secret-password for alice".to_owned()),
            "super-secret-password",
            "alice",
        );
        let redacted = format!("{redacted}");
        assert!(redacted.contains("[REDACTED]"));
        assert!(!redacted.contains("super-secret-password"));
        assert!(!redacted.contains("alice"));
    }

    #[test]
    fn native_runtime_ftp_protocol_runs_real_crud_probe_and_gates_ssh_features() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("server runtime");
        let server = server_runtime.block_on(MockFtpServer::start(MockBehavior::default()));
        server.seed_file("/pub/hello.txt", b"hello-ftp");
        let temp = tempfile::tempdir().expect("tempdir");
        let paths = RuntimePaths::for_data_dir(temp.path().join("workspace"));
        let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("FTP node".to_owned()),
                protocol: Some("ftp".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("alice".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("super-secret-password")),
                ..MachineInput::default()
            })
            .expect("create ftp node");
        let node_id = node.id.to_string();
        assert_eq!(node.protocol, MachineProtocol::Ftp);

        let checked = runtime.check_node_blocking(&node_id).expect("check ftp");
        assert_eq!(checked.status, MachineStatus::Online);
        assert!(checked.refresh_error.is_empty());
        assert!(
            !paths.data_dir.join("known-hosts").exists(),
            "FTP probe must not create known_hosts"
        );

        let listing = runtime
            .list_ftp_directory_blocking(&node_id, Some("/"))
            .expect("root listing");
        assert!(listing.entries.iter().any(|entry| entry.name == "pub"));
        let pub_listing = runtime
            .list_ftp_directory_blocking(&node_id, Some("/pub"))
            .expect("pub listing");
        assert_eq!(pub_listing.path, "/pub");
        assert_eq!(pub_listing.parent.as_deref(), Some("/"));
        assert!(
            pub_listing
                .entries
                .iter()
                .any(|entry| entry.name == "hello.txt" && matches!(entry.kind, FtpEntryKind::File))
        );

        let source = temp.path().join("upload.txt");
        fs::write(&source, b"uploaded").expect("write source");
        let uploaded = runtime
            .upload_ftp_file_blocking(
                &node_id,
                &source,
                "/pub/upload.txt",
                CancellationToken::new(),
            )
            .expect("upload");
        assert_eq!(uploaded.bytes, 8);
        assert_eq!(
            server.file("/pub/upload.txt").as_deref(),
            Some(b"uploaded".as_slice())
        );

        assert_eq!(
            runtime
                .make_ftp_directory_blocking(&node_id, "/pub/newdir")
                .expect("mkdir"),
            "/pub/newdir"
        );
        assert!(server.has_dir("/pub/newdir"));
        assert_eq!(
            runtime
                .rename_ftp_entry_blocking(&node_id, "/pub/upload.txt", "/pub/renamed.txt")
                .expect("rename"),
            "/pub/renamed.txt"
        );

        let downloaded = runtime
            .download_ftp_file_blocking(&node_id, "/pub/renamed.txt")
            .expect("download");
        assert_eq!(downloaded.bytes, 8);
        assert_eq!(
            fs::read(&downloaded.local_path).expect("read downloaded"),
            b"uploaded"
        );
        assert_eq!(
            fs::canonicalize(downloaded.local_path.parent().expect("download parent"))
                .expect("canonical download parent"),
            fs::canonicalize(paths.data_dir.join("downloads").join(&node_id))
                .expect("canonical expected download directory")
        );

        let removal = runtime
            .remove_ftp_entry_blocking(&node_id, "/pub/renamed.txt", false)
            .expect("remove file");
        assert_eq!(removal.removed_files, 1);
        let second = runtime
            .remove_ftp_entry_blocking(&node_id, "/pub/hello.txt", false)
            .expect("remove source file");
        assert_eq!(second.removed_files, 1);
        let error = runtime
            .remove_ftp_entry_blocking(&node_id, "/", false)
            .expect_err("remove root");
        assert_eq!(error.code(), "FTP_INVALID_PATH");
        let empty = runtime
            .remove_ftp_entry_blocking(&node_id, "/pub/newdir", false)
            .expect("remove empty dir");
        assert_eq!(empty.removed_directories, 1);

        let probe = HostKeyProbe {
            host: "127.0.0.1".to_owned(),
            port: server.address.port(),
            algorithm: "ssh-ed25519".to_owned(),
            fingerprint: format!("SHA256:{}", "A".repeat(43)),
            public_key: "invalid-but-unused".to_owned(),
        };
        for result in [
            runtime.probe_host_key_blocking(&node_id).map(|_| ()),
            runtime
                .trust_host_key_blocking(&node_id, &probe)
                .map(|_| ()),
            runtime.reset_host_key_blocking(&node_id).map(|_| ()),
        ] {
            let error = result.expect_err("non-SSH host key operation");
            assert_eq!(error.code(), "INVALID_ARGUMENT");
            assert!(error.to_string().contains("仅支持 SSH 节点"), "{error}");
        }
        assert!(
            !paths.data_dir.join("known-hosts").exists(),
            "host-key gates must not create known_hosts"
        );

        let ftps = runtime
            .create_node_blocking(MachineInput {
                name: Some("FTPS node".to_owned()),
                protocol: Some("ftps".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("alice".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("super-secret-password")),
                ..MachineInput::default()
            })
            .expect("create ftps node");
        let checked = runtime
            .check_node_blocking(&ftps.id.to_string())
            .expect("check ftps");
        assert_eq!(checked.status, MachineStatus::Offline);
        assert!(
            checked.refresh_error.contains("FTP_TLS_REQUIRED"),
            "{:?}",
            checked.refresh_error
        );
        assert!(!checked.refresh_error.contains("super-secret-password"));

        let proxied = runtime
            .create_node_blocking(MachineInput {
                name: Some("FTP via proxy".to_owned()),
                protocol: Some("ftp".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("alice".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("super-secret-password")),
                proxy_jump: Some("ops@jump.example:22".to_owned()),
                ..MachineInput::default()
            })
            .expect("create proxied ftp");
        let report = runtime
            .record_status_blocking(&proxied.id.to_string(), MachineStatusReport::default())
            .expect("record default");
        assert_eq!(report.status, MachineStatus::Unchecked);
        let checked = runtime
            .check_node_blocking(&proxied.id.to_string())
            .expect("check proxied ftp");
        assert_eq!(checked.status, MachineStatus::Offline);
        assert!(
            checked.refresh_error.contains("ProxyJump"),
            "{:?}",
            checked.refresh_error
        );
    }

    #[tokio::test]
    async fn ftp_timeout_is_stable_and_closes_hanging_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let address = listener.local_addr().expect("address");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut buffer = [0_u8; 1];
            let _ = socket.read(&mut buffer).await;
        });
        let config = FtpRuntimeConfig::new("127.0.0.1", address.port(), "alice", "secret")
            .with_timeouts(
                Duration::from_millis(80),
                Duration::from_millis(80),
                Duration::from_millis(80),
            );
        let error = tokio::time::timeout(Duration::from_secs(2), ftp_test_connection(&config))
            .await
            .expect("test timeout")
            .expect_err("hanging server timeout");
        assert_eq!(error.code(), "FTP_TIMEOUT");
        assert!(error.to_string().contains("FTP 操作超时"));
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .expect("server timeout")
            .expect("server join");
    }

    #[tokio::test]
    async fn ftp_cancellation_aborts_download_and_removes_partial_file() {
        let started = Arc::new(Notify::new());
        let server = MockFtpServer::start(MockBehavior {
            retr_chunk_delay: Duration::from_millis(15),
            retr_chunk_size: 8,
            retr_started: Some(Arc::clone(&started)),
            ..MockBehavior::default()
        })
        .await;
        server.seed_file("/pub/large.bin", &vec![b'x'; 4096]);
        let cancel = CancellationToken::new();
        let config = test_config(&server).with_cancel(cancel.clone());
        let temp = tempfile::tempdir().expect("tempdir");
        let destination = temp.path().join("large.bin");
        let task_config = config.clone();
        let task_destination = destination.clone();
        let task = tokio::spawn(async move {
            ftp_download_file(
                &task_config,
                "/pub/large.bin",
                &task_destination,
                FtpLocalWritePolicy::RefuseExisting,
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(3), started.notified())
            .await
            .expect("download start timeout");
        cancel.cancel();
        let error = tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .expect("cancel timeout")
            .expect("join")
            .expect_err("cancelled download");
        assert!(matches!(
            error,
            RuntimeError::Transport(TransportError::Cancelled)
        ));
        assert!(!destination.exists());
        assert!(part_files(temp.path()).is_empty());

        let pre_cancelled = CancellationToken::new();
        pre_cancelled.cancel();
        let error = ftp_test_connection(&test_config(&server).with_cancel(pre_cancelled))
            .await
            .expect_err("pre-cancelled");
        assert!(matches!(
            error,
            RuntimeError::Transport(TransportError::Cancelled)
        ));
    }
}

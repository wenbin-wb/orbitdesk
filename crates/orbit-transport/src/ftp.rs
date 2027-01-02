//! Pure Rust FTP / explicit FTPS client.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize;

use crate::error::TransportError;
use crate::ssh::SecretText;
use crate::target::TcpTarget;

pub const MAX_FTP_RESPONSE_LINE_BYTES: usize = 8 * 1024;
pub const MAX_FTP_RESPONSE_LINES: usize = 64;
pub const MAX_FTP_RESPONSE_BYTES: usize = 128 * 1024;
pub const MAX_FTP_COMMAND_BYTES: usize = 8 * 1024;
pub const MAX_FTP_PATH_BYTES: usize = 4 * 1024;
pub const MAX_FTP_DIRECTORY_ENTRIES: usize = 20_000;
pub const MAX_FTP_FEATURES: usize = 256;
pub const DEFAULT_FTP_MAX_TRANSFER_BYTES: u64 = 256 * 1024 * 1024;
const MAX_FTP_TIMEOUT: Duration = Duration::from_secs(3_600);
const MAX_FTP_CREDENTIAL_BYTES: usize = 512;
const MAX_FTP_EXTRA_ROOTS: usize = 16;
const MAX_FTP_EXTRA_ROOT_BYTES: usize = 64 * 1024;
const DATA_BUFFER_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FtpSecurity {
    #[default]
    Plain,
    ExplicitTls,
}

impl FtpSecurity {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Plain => "plaintext FTP (no TLS)",
            Self::ExplicitTls => "explicit FTPS (AUTH TLS)",
        }
    }

    pub const fn is_plaintext(self) -> bool {
        matches!(self, Self::Plain)
    }

    pub const fn is_encrypted(self) -> bool {
        matches!(self, Self::ExplicitTls)
    }
}

#[derive(Clone)]
pub struct FtpConfig {
    pub host: String,
    pub port: u16,
    pub username: SecretText,
    pub password: SecretText,
    pub security: FtpSecurity,
    pub passive: bool,
    pub connect_timeout: Duration,
    pub control_timeout: Duration,
    pub data_timeout: Duration,
    pub max_transfer_bytes: u64,
    pub cancel: CancellationToken,
    extra_root_certificates: Vec<Vec<u8>>,
}

impl Default for FtpConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 21,
            username: SecretText::new(""),
            password: SecretText::new(""),
            security: FtpSecurity::Plain,
            passive: true,
            connect_timeout: Duration::from_secs(10),
            control_timeout: Duration::from_secs(20),
            data_timeout: Duration::from_secs(30),
            max_transfer_bytes: DEFAULT_FTP_MAX_TRANSFER_BYTES,
            cancel: CancellationToken::new(),
            extra_root_certificates: Vec::new(),
        }
    }
}

impl From<&FtpConfig> for FtpConfig {
    fn from(config: &FtpConfig) -> Self {
        config.clone()
    }
}

impl fmt::Debug for FtpConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &"[REDACTED]")
            .field("password", &"[REDACTED]")
            .field("security", &self.security)
            .field("plaintext", &self.security.is_plaintext())
            .field("passive", &self.passive)
            .field("connect_timeout", &self.connect_timeout)
            .field("control_timeout", &self.control_timeout)
            .field("data_timeout", &self.data_timeout)
            .field("max_transfer_bytes", &self.max_transfer_bytes)
            .field(
                "extra_root_certificates",
                &self.extra_root_certificates.len(),
            )
            .finish()
    }
}

impl FtpConfig {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            username: SecretText::new(username),
            password: SecretText::new(password),
            ..Self::default()
        }
    }

    pub fn with_explicit_tls(mut self) -> Self {
        self.security = FtpSecurity::ExplicitTls;
        self
    }

    pub fn with_security(mut self, security: FtpSecurity) -> Self {
        self.security = security;
        self
    }

    pub fn with_passive(mut self, passive: bool) -> Self {
        self.passive = passive;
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

    pub fn with_max_transfer_bytes(mut self, max_transfer_bytes: u64) -> Self {
        self.max_transfer_bytes = max_transfer_bytes;
        self
    }

    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }

    /// Adds a DER-encoded trust anchor for private/test CAs. Native platform
    /// roots remain enabled and hostname verification is never bypassed.
    pub fn with_extra_root_certificate(mut self, certificate_der: impl Into<Vec<u8>>) -> Self {
        self.extra_root_certificates.push(certificate_der.into());
        self
    }

    pub fn is_plaintext(&self) -> bool {
        self.security.is_plaintext()
    }

    pub fn validate(&self) -> Result<(), TransportError> {
        let target = TcpTarget::new(&self.host, self.port)
            .map_err(|_| TransportError::FtpInvalidConfig("FTP 主机或端口无效".to_owned()))?;
        let _ = target.host();
        if !self.passive {
            return Err(TransportError::FtpUnsupportedMode);
        }
        validate_timeout(self.connect_timeout, "FTP 连接超时")?;
        validate_timeout(self.control_timeout, "FTP 控制超时")?;
        validate_timeout(self.data_timeout, "FTP 数据传输超时")?;
        if self.max_transfer_bytes == 0 {
            return Err(TransportError::FtpInvalidConfig(
                "FTP 最大传输字节必须大于 0".to_owned(),
            ));
        }
        let username = self.username.expose();
        if username.is_empty()
            || username.len() > MAX_FTP_CREDENTIAL_BYTES
            || username.chars().any(char::is_control)
        {
            return Err(TransportError::FtpInvalidConfig(
                "FTP 用户名无效".to_owned(),
            ));
        }
        let password = self.password.expose();
        if password.len() > MAX_FTP_CREDENTIAL_BYTES || password.chars().any(char::is_control) {
            return Err(TransportError::FtpInvalidConfig("FTP 密码无效".to_owned()));
        }
        if self.extra_root_certificates.len() > MAX_FTP_EXTRA_ROOTS
            || self.extra_root_certificates.iter().any(|certificate| {
                certificate.is_empty() || certificate.len() > MAX_FTP_EXTRA_ROOT_BYTES
            })
        {
            return Err(TransportError::FtpInvalidConfig(
                "FTP 额外根证书数量或长度超过上限".to_owned(),
            ));
        }
        Ok(())
    }
}

fn validate_timeout(value: Duration, label: &'static str) -> Result<(), TransportError> {
    if value.is_zero() || value > MAX_FTP_TIMEOUT {
        return Err(TransportError::FtpInvalidConfig(format!(
            "{label}必须在 1ms 到 3600s 之间"
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpResponse {
    pub code: u16,
    pub lines: Vec<String>,
}

impl FtpResponse {
    pub fn message(&self) -> String {
        self.lines.join("\n")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtpEntryKind {
    File,
    Directory,
    Link,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpEntry {
    pub name: String,
    pub kind: FtpEntryKind,
    pub size: Option<u64>,
    pub modified: Option<String>,
}

enum ControlStream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl ControlStream {
    async fn read_byte(&mut self) -> std::io::Result<u8> {
        let mut byte = [0_u8; 1];
        match self {
            Self::Plain(stream) => stream.read_exact(&mut byte).await.map(|_| byte[0]),
            Self::Tls(stream) => stream.read_exact(&mut byte).await.map(|_| byte[0]),
        }
    }

    async fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Plain(stream) => stream.write_all(bytes).await,
            Self::Tls(stream) => stream.write_all(bytes).await,
        }
    }

    async fn shutdown(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(stream) => stream.shutdown().await,
            Self::Tls(stream) => stream.shutdown().await,
        }
    }
}

enum DataStream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl DataStream {
    async fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(buffer).await,
            Self::Tls(stream) => stream.read(buffer).await,
        }
    }

    async fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Plain(stream) => stream.write_all(bytes).await,
            Self::Tls(stream) => stream.write_all(bytes).await,
        }
    }

    async fn shutdown(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(stream) => stream.shutdown().await,
            Self::Tls(stream) => stream.shutdown().await,
        }
    }
}

pub struct FtpClient {
    config: FtpConfig,
    host: String,
    stream: ControlStream,
    features: Vec<String>,
    tls_config: Option<Arc<ClientConfig>>,
    server_name: Option<ServerName<'static>>,
    data_tls: bool,
    closed: bool,
}

impl fmt::Debug for FtpClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FtpClient")
            .field("host", &self.host)
            .field("port", &self.config.port)
            .field("security", &self.config.security)
            .field("data_tls", &self.data_tls)
            .field("features", &self.features)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl FtpClient {
    pub async fn connect(config: impl Into<FtpConfig>) -> Result<Self, TransportError> {
        let config = config.into();
        config.validate()?;
        let target = TcpTarget::new(&config.host, config.port)
            .map_err(|_| TransportError::FtpInvalidConfig("FTP 主机或端口无效".to_owned()))?;
        let host = target.host().to_owned();
        let cancel = config.cancel.clone();
        let connect_result = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                config.connect_timeout,
                TcpStream::connect((host.as_str(), config.port)),
            ) => result,
        };
        let socket = match connect_result {
            Ok(Ok(socket)) => socket,
            Ok(Err(error)) => return Err(TransportError::FtpIo(error.to_string())),
            Err(_) => return Err(TransportError::FtpTimeout),
        };
        let _ = socket.set_nodelay(true);
        let mut stream = ControlStream::Plain(socket);
        let greeting =
            read_control_response(&mut stream, config.control_timeout, &config.cancel).await?;
        if greeting.code != 220 {
            return Err(TransportError::FtpServer {
                code: greeting.code,
            });
        }
        let mut tls_config = None;
        let mut server_name = None;
        if config.security == FtpSecurity::ExplicitTls {
            let client_config = build_tls_config(&config)?;
            let name = ServerName::try_from(host.clone()).map_err(|_| TransportError::FtpTls)?;
            write_control_bytes(
                &mut stream,
                b"AUTH TLS\r\n",
                config.control_timeout,
                &config.cancel,
            )
            .await?;
            let response =
                read_control_response(&mut stream, config.control_timeout, &config.cancel).await?;
            if response.code != 234 {
                return Err(TransportError::FtpTlsRequired);
            }
            let plain = match stream {
                ControlStream::Plain(socket) => socket,
                ControlStream::Tls(_) => return Err(TransportError::FtpTls),
            };
            let connector = TlsConnector::from(Arc::clone(&client_config));
            let tls = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(
                    config.control_timeout,
                    connector.connect(name.clone(), plain),
                ) => match result {
                    Ok(Ok(stream)) => stream,
                    Ok(Err(_)) => return Err(TransportError::FtpTls),
                    Err(_) => return Err(TransportError::FtpTimeout),
                }
            };
            stream = ControlStream::Tls(Box::new(tls));
            tls_config = Some(client_config);
            server_name = Some(name);
        }
        let mut client = Self {
            config,
            host,
            stream,
            features: Vec::new(),
            tls_config,
            server_name,
            data_tls: false,
            closed: false,
        };
        client.login().await?;
        if client.config.security == FtpSecurity::ExplicitTls {
            client
                .command_expect("PBSZ 0", &[200])
                .await
                .map_err(|error| match error {
                    TransportError::FtpServer { .. } => TransportError::FtpTlsRequired,
                    other => other,
                })?;
            let response = client.send_command("PROT P").await?;
            if response.code != 200 {
                return Err(TransportError::FtpTlsRequired);
            }
            client.data_tls = true;
        }
        client.load_features().await?;
        client.command_expect("TYPE I", &[200]).await?;
        Ok(client)
    }

    pub fn security(&self) -> FtpSecurity {
        self.config.security
    }

    pub fn is_plaintext(&self) -> bool {
        self.config.is_plaintext()
    }

    pub fn features(&self) -> &[String] {
        &self.features
    }

    pub fn has_feature(&self, feature: &str) -> bool {
        self.features.iter().any(|line| {
            line.eq_ignore_ascii_case(feature)
                || line
                    .split_whitespace()
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(feature))
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub async fn pwd(&mut self) -> Result<String, TransportError> {
        let response = self.command_expect("PWD", &[257]).await?;
        parse_quoted_path_response(&response)
    }

    pub async fn cwd(&mut self, path: &str) -> Result<(), TransportError> {
        let path = normalize_ftp_path(path)?;
        self.command_expect(&format!("CWD {path}"), &[250]).await?;
        Ok(())
    }

    pub async fn size(&mut self, path: &str) -> Result<u64, TransportError> {
        let path = normalize_ftp_path(path)?;
        let response = self.command_expect(&format!("SIZE {path}"), &[213]).await?;
        parse_u64_response(&response, "FTP SIZE 响应无效")
    }

    pub async fn mdtm(&mut self, path: &str) -> Result<String, TransportError> {
        let path = normalize_ftp_path(path)?;
        let response = self.command_expect(&format!("MDTM {path}"), &[213]).await?;
        let value = response
            .lines
            .last()
            .map(|line| line.trim().to_owned())
            .filter(|value| valid_mdtm(value))
            .ok_or_else(|| TransportError::FtpProtocol("FTP MDTM 响应无效".to_owned()))?;
        Ok(value)
    }

    pub async fn noop(&mut self) -> Result<(), TransportError> {
        self.command_expect("NOOP", &[200]).await?;
        Ok(())
    }

    pub async fn refresh_features(&mut self) -> Result<Vec<String>, TransportError> {
        self.load_features().await?;
        Ok(self.features.clone())
    }

    pub async fn feat(&mut self) -> Result<Vec<String>, TransportError> {
        self.refresh_features().await
    }

    pub async fn list(&mut self, path: Option<&str>) -> Result<Vec<FtpEntry>, TransportError> {
        let normalized = path.map(normalize_ftp_path).transpose()?;
        let mlsd_command = match &normalized {
            Some(path) => format!("MLSD {path}"),
            None => "MLSD".to_owned(),
        };
        let (mut data, response) = self.start_data_command(&mlsd_command).await?;
        if matches!(response.code, 125 | 150) {
            let bytes = match self.read_listing_data(&mut data).await {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.abort_transfer(data, None).await;
                    return Err(error);
                }
            };
            self.finish_data_transfer(data).await?;
            return parse_mlsd_listing(&bytes);
        }
        drop(data);
        if !matches!(response.code, 500 | 502 | 504) {
            return Err(TransportError::FtpServer {
                code: response.code,
            });
        }
        let list_command = match &normalized {
            Some(path) => format!("LIST {path}"),
            None => "LIST".to_owned(),
        };
        let (mut data, response) = self.start_data_command(&list_command).await?;
        if !matches!(response.code, 125 | 150) {
            drop(data);
            return Err(TransportError::FtpServer {
                code: response.code,
            });
        }
        let bytes = match self.read_listing_data(&mut data).await {
            Ok(bytes) => bytes,
            Err(error) => {
                self.abort_transfer(data, None).await;
                return Err(error);
            }
        };
        self.finish_data_transfer(data).await?;
        parse_unix_listing(&bytes)
    }

    pub async fn download(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        let mut output = Vec::new();
        self.retr_to(path, &mut output).await?;
        Ok(output)
    }

    pub async fn retr_to<W: AsyncWrite + Unpin>(
        &mut self,
        path: &str,
        writer: &mut W,
    ) -> Result<u64, TransportError> {
        let path = normalize_ftp_path(path)?;
        self.ensure_usable()?;
        let (mut data, response) = self.start_data_command(&format!("RETR {path}")).await?;
        if !matches!(response.code, 125 | 150) {
            let _ = data.shutdown().await;
            return Err(TransportError::FtpServer {
                code: response.code,
            });
        }
        match self.copy_download(&mut data, writer).await {
            Ok(transferred) => {
                self.finish_data_transfer(data).await?;
                Ok(transferred)
            }
            Err(error) => {
                self.abort_transfer(data, None).await;
                Err(error)
            }
        }
    }

    pub async fn upload(&mut self, path: &str, data: &[u8]) -> Result<u64, TransportError> {
        let mut reader = data;
        self.stor_from(path, &mut reader).await
    }

    pub async fn stor_from<R: AsyncRead + Unpin>(
        &mut self,
        path: &str,
        reader: &mut R,
    ) -> Result<u64, TransportError> {
        let path = normalize_ftp_path(path)?;
        self.ensure_usable()?;
        let (mut data, response) = self.start_data_command(&format!("STOR {path}")).await?;
        if !matches!(response.code, 125 | 150) {
            let _ = data.shutdown().await;
            return Err(TransportError::FtpServer {
                code: response.code,
            });
        }
        match self.copy_upload(&mut data, reader).await {
            Ok(transferred) => {
                self.finish_data_transfer(data).await?;
                Ok(transferred)
            }
            Err(error) => {
                self.abort_transfer(data, Some(&path)).await;
                Err(error)
            }
        }
    }

    pub async fn mkd(&mut self, path: &str) -> Result<String, TransportError> {
        let path = normalize_ftp_path(path)?;
        let response = self.command_expect(&format!("MKD {path}"), &[257]).await?;
        parse_quoted_path_response(&response)
    }

    pub async fn rmd(&mut self, path: &str) -> Result<(), TransportError> {
        let path = normalize_ftp_path(path)?;
        self.command_expect(&format!("RMD {path}"), &[250]).await?;
        Ok(())
    }

    pub async fn dele(&mut self, path: &str) -> Result<(), TransportError> {
        let path = normalize_ftp_path(path)?;
        self.command_expect(&format!("DELE {path}"), &[250]).await?;
        Ok(())
    }

    pub async fn rename(&mut self, from: &str, to: &str) -> Result<(), TransportError> {
        let from = normalize_ftp_path(from)?;
        let to = normalize_ftp_path(to)?;
        self.command_expect(&format!("RNFR {from}"), &[350]).await?;
        self.command_expect(&format!("RNTO {to}"), &[250]).await?;
        Ok(())
    }

    pub async fn quit(&mut self) -> Result<(), TransportError> {
        if self.closed {
            return Ok(());
        }
        let result = self.send_command("QUIT").await;
        self.closed = true;
        let _ = self.stream.shutdown().await;
        let response = result?;
        if response.code != 221 {
            return Err(TransportError::FtpServer {
                code: response.code,
            });
        }
        Ok(())
    }

    pub async fn close(&mut self) {
        if self.closed {
            let _ = self.stream.shutdown().await;
            return;
        }
        let _ = self.quit().await;
    }

    fn ensure_usable(&self) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if self.config.cancel.is_cancelled() {
            return Err(TransportError::Cancelled);
        }
        Ok(())
    }

    async fn login(&mut self) -> Result<(), TransportError> {
        let mut command = Vec::with_capacity(16 + self.config.username.expose().len());
        command.extend_from_slice(b"USER ");
        command.extend_from_slice(self.config.username.expose().as_bytes());
        let response = self.send_sensitive_command(command).await?;
        match response.code {
            230 => return Ok(()),
            331 => {}
            430 | 530 | 531 | 532 => return Err(TransportError::FtpAuthenticationFailed),
            code => return Err(TransportError::FtpServer { code }),
        }
        let mut command = Vec::with_capacity(16 + self.config.password.expose().len());
        command.extend_from_slice(b"PASS ");
        command.extend_from_slice(self.config.password.expose().as_bytes());
        let response = self.send_sensitive_command(command).await?;
        match response.code {
            230 | 202 => Ok(()),
            430 | 530 | 531 | 532 => Err(TransportError::FtpAuthenticationFailed),
            code => Err(TransportError::FtpServer { code }),
        }
    }

    async fn load_features(&mut self) -> Result<(), TransportError> {
        let response = self.send_command("FEAT").await?;
        if matches!(response.code, 500 | 502 | 504) {
            self.features.clear();
            return Ok(());
        }
        if response.code != 211 {
            return Err(TransportError::FtpServer {
                code: response.code,
            });
        }
        let mut features = Vec::new();
        for line in response.lines {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("features:")
                || trimmed.eq_ignore_ascii_case("end")
            {
                continue;
            }
            if features.len() >= MAX_FTP_FEATURES {
                return Err(TransportError::FtpProtocol(
                    "FTP FEAT 特性数量超过上限".to_owned(),
                ));
            }
            features.push(trimmed.to_owned());
        }
        self.features = features;
        Ok(())
    }

    async fn send_command(&mut self, command: &str) -> Result<FtpResponse, TransportError> {
        self.ensure_usable()?;
        if command.is_empty()
            || command.len() > MAX_FTP_COMMAND_BYTES
            || command
                .chars()
                .any(|character| character == '\0' || character.is_control())
        {
            return Err(TransportError::FtpProtocol("FTP 命令无效".to_owned()));
        }
        let mut bytes = Vec::with_capacity(command.len() + 2);
        bytes.extend_from_slice(command.as_bytes());
        bytes.extend_from_slice(b"\r\n");
        let result = write_control_bytes(
            &mut self.stream,
            &bytes,
            self.config.control_timeout,
            &self.config.cancel,
        )
        .await;
        bytes.zeroize();
        result?;
        read_control_response(
            &mut self.stream,
            self.config.control_timeout,
            &self.config.cancel,
        )
        .await
    }

    async fn send_sensitive_command(
        &mut self,
        mut bytes: Vec<u8>,
    ) -> Result<FtpResponse, TransportError> {
        self.ensure_usable()?;
        if bytes.len() + 2 > MAX_FTP_COMMAND_BYTES {
            bytes.zeroize();
            return Err(TransportError::FtpProtocol("FTP 命令无效".to_owned()));
        }
        bytes.extend_from_slice(b"\r\n");
        let result = write_control_bytes(
            &mut self.stream,
            &bytes,
            self.config.control_timeout,
            &self.config.cancel,
        )
        .await;
        bytes.zeroize();
        result?;
        read_control_response(
            &mut self.stream,
            self.config.control_timeout,
            &self.config.cancel,
        )
        .await
    }

    async fn command_expect(
        &mut self,
        command: &str,
        expected: &[u16],
    ) -> Result<FtpResponse, TransportError> {
        let response = self.send_command(command).await?;
        if expected.contains(&response.code) {
            Ok(response)
        } else {
            Err(TransportError::FtpServer {
                code: response.code,
            })
        }
    }

    async fn open_passive_data(&mut self) -> Result<TcpStream, TransportError> {
        self.ensure_usable()?;
        let port = match self.epsv_port().await? {
            Some(port) => port,
            None => self.pasv_port().await?,
        };
        let cancel = self.config.cancel.clone();
        let socket = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                self.config.connect_timeout,
                TcpStream::connect((self.host.as_str(), port)),
            ) => match result {
                Ok(Ok(socket)) => socket,
                Ok(Err(error)) => return Err(TransportError::FtpIo(error.to_string())),
                Err(_) => return Err(TransportError::FtpTimeout),
            }
        };
        let _ = socket.set_nodelay(true);
        Ok(socket)
    }

    async fn wrap_data_tls(&mut self, socket: TcpStream) -> Result<DataStream, TransportError> {
        let tls_config = self
            .tls_config
            .as_ref()
            .cloned()
            .ok_or(TransportError::FtpTls)?;
        let server_name = self
            .server_name
            .as_ref()
            .cloned()
            .ok_or(TransportError::FtpTls)?;
        let connector = TlsConnector::from(tls_config);
        let cancel = self.config.cancel.clone();
        let tls = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                self.config.connect_timeout,
                connector.connect(server_name, socket),
            ) => match result {
                Ok(Ok(stream)) => stream,
                Ok(Err(_)) => return Err(TransportError::FtpTls),
                Err(_) => return Err(TransportError::FtpTimeout),
            }
        };
        Ok(DataStream::Tls(Box::new(tls)))
    }

    async fn epsv_port(&mut self) -> Result<Option<u16>, TransportError> {
        let response = self.send_command("EPSV").await?;
        if response.code == 229 {
            return parse_epsv_port(&response).map(Some);
        }
        if matches!(response.code, 500 | 502 | 504 | 522) {
            return Ok(None);
        }
        Err(TransportError::FtpServer {
            code: response.code,
        })
    }

    async fn pasv_port(&mut self) -> Result<u16, TransportError> {
        let response = self.command_expect("PASV", &[227]).await?;
        parse_pasv_port(&response)
    }

    async fn start_data_command(
        &mut self,
        command: &str,
    ) -> Result<(DataStream, FtpResponse), TransportError> {
        let socket = self.open_passive_data().await?;
        match self.send_command(command).await {
            Ok(response) if matches!(response.code, 125 | 150) && self.data_tls => {
                match self.wrap_data_tls(socket).await {
                    Ok(data) => Ok((data, response)),
                    Err(error) => {
                        self.closed = true;
                        let _ = self.stream.shutdown().await;
                        Err(error)
                    }
                }
            }
            Ok(response) => Ok((DataStream::Plain(socket), response)),
            Err(error) => Err(error),
        }
    }

    async fn finish_data_transfer(&mut self, data: DataStream) -> Result<(), TransportError> {
        let _ = data_shutdown_timeout(data, self.config.data_timeout).await;
        let response = read_control_response(
            &mut self.stream,
            self.config.control_timeout,
            &self.config.cancel,
        )
        .await?;
        if matches!(response.code, 226 | 250) {
            Ok(())
        } else {
            Err(TransportError::FtpServer {
                code: response.code,
            })
        }
    }

    async fn read_listing_data(
        &mut self,
        data: &mut DataStream,
    ) -> Result<Vec<u8>, TransportError> {
        let mut output = Vec::new();
        let mut buffer = vec![0_u8; DATA_BUFFER_BYTES];
        loop {
            let cancel = self.config.cancel.clone();
            let read = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(self.config.data_timeout, data.read(&mut buffer)) => match result {
                    Ok(Ok(read)) => read,
                    Ok(Err(error)) => return Err(TransportError::FtpIo(error.to_string())),
                    Err(_) => return Err(TransportError::FtpTimeout),
                }
            };
            if read == 0 {
                break;
            }
            if output.len().saturating_add(read) as u64 > self.config.max_transfer_bytes {
                return Err(TransportError::FtpTransferTooLarge);
            }
            output.extend_from_slice(&buffer[..read]);
        }
        Ok(output)
    }

    async fn copy_download<W: AsyncWrite + Unpin>(
        &mut self,
        data: &mut DataStream,
        writer: &mut W,
    ) -> Result<u64, TransportError> {
        let mut transferred = 0u64;
        let mut buffer = vec![0_u8; DATA_BUFFER_BYTES];
        loop {
            let cancel = self.config.cancel.clone();
            let read = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(self.config.data_timeout, data.read(&mut buffer)) => match result {
                    Ok(Ok(read)) => read,
                    Ok(Err(error)) => return Err(TransportError::FtpIo(error.to_string())),
                    Err(_) => return Err(TransportError::FtpTimeout),
                }
            };
            if read == 0 {
                break;
            }
            if transferred.saturating_add(read as u64) > self.config.max_transfer_bytes {
                return Err(TransportError::FtpTransferTooLarge);
            }
            let cancel = self.config.cancel.clone();
            tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(self.config.data_timeout, writer.write_all(&buffer[..read])) => match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => return Err(TransportError::FtpIo(error.to_string())),
                    Err(_) => return Err(TransportError::FtpTimeout),
                }
            }
            transferred = transferred.saturating_add(read as u64);
        }
        Ok(transferred)
    }

    async fn copy_upload<R: AsyncRead + Unpin>(
        &mut self,
        data: &mut DataStream,
        reader: &mut R,
    ) -> Result<u64, TransportError> {
        let mut transferred = 0u64;
        let mut buffer = vec![0_u8; DATA_BUFFER_BYTES];
        loop {
            let cancel = self.config.cancel.clone();
            let read = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(self.config.data_timeout, reader.read(&mut buffer)) => match result {
                    Ok(Ok(read)) => read,
                    Ok(Err(error)) => return Err(TransportError::FtpIo(error.to_string())),
                    Err(_) => return Err(TransportError::FtpTimeout),
                }
            };
            if read == 0 {
                break;
            }
            if transferred.saturating_add(read as u64) > self.config.max_transfer_bytes {
                return Err(TransportError::FtpTransferTooLarge);
            }
            let cancel = self.config.cancel.clone();
            tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(self.config.data_timeout, data.write_all(&buffer[..read])) => match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => return Err(TransportError::FtpIo(error.to_string())),
                    Err(_) => return Err(TransportError::FtpTimeout),
                }
            }
            transferred = transferred.saturating_add(read as u64);
        }
        Ok(transferred)
    }

    async fn abort_transfer(&mut self, data: DataStream, delete_path: Option<&str>) {
        let _ = data_shutdown_timeout(data, self.config.data_timeout).await;
        let cleanup_timeout = self.config.control_timeout.min(Duration::from_millis(800));
        let terminal = match timeout(
            cleanup_timeout,
            read_control_response_inner(&mut self.stream),
        )
        .await
        {
            Ok(Ok(response)) => Some(response),
            _ => None,
        };
        let needs_abor = terminal
            .as_ref()
            .is_some_and(|response| response.code == 426);
        if needs_abor || terminal.is_none() {
            let _ = timeout(cleanup_timeout, self.stream.write_all(b"ABOR\r\n")).await;
            for _ in 0..2 {
                match timeout(
                    cleanup_timeout,
                    read_control_response_inner(&mut self.stream),
                )
                .await
                {
                    Ok(Ok(response)) if matches!(response.code, 225 | 226) => break,
                    Ok(Ok(_)) => continue,
                    _ => break,
                }
            }
        }
        if let Some(path) = delete_path {
            let mut command = format!("DELE {path}\r\n").into_bytes();
            let written = timeout(cleanup_timeout, self.stream.write_all(&command)).await;
            command.zeroize();
            if matches!(written, Ok(Ok(()))) {
                let _ = timeout(
                    cleanup_timeout,
                    read_control_response_inner(&mut self.stream),
                )
                .await;
            }
        }
        self.closed = true;
        let _ = timeout(cleanup_timeout, self.stream.shutdown()).await;
    }
}

impl Drop for FtpClient {
    fn drop(&mut self) {
        self.closed = true;
    }
}

async fn data_shutdown_timeout(
    mut data: DataStream,
    timeout_duration: Duration,
) -> Result<(), std::io::Error> {
    timeout(timeout_duration, data.shutdown())
        .await
        .unwrap_or(Ok(()))
}

async fn write_control_bytes(
    stream: &mut ControlStream,
    bytes: &[u8],
    timeout_duration: Duration,
    cancel: &CancellationToken,
) -> Result<(), TransportError> {
    tokio::select! {
        _ = cancel.cancelled() => Err(TransportError::Cancelled),
        result = timeout(timeout_duration, stream.write_all(bytes)) => match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(TransportError::FtpIo(error.to_string())),
            Err(_) => Err(TransportError::FtpTimeout),
        }
    }
}

async fn read_control_response(
    stream: &mut ControlStream,
    timeout_duration: Duration,
    cancel: &CancellationToken,
) -> Result<FtpResponse, TransportError> {
    tokio::select! {
        _ = cancel.cancelled() => Err(TransportError::Cancelled),
        result = timeout(timeout_duration, read_control_response_inner(stream)) => match result {
            Ok(result) => result,
            Err(_) => Err(TransportError::FtpTimeout),
        }
    }
}

async fn read_control_response_inner(
    stream: &mut ControlStream,
) -> Result<FtpResponse, TransportError> {
    let first = read_control_line(stream).await?;
    let bytes = first.as_bytes();
    if bytes.len() < 4 || !bytes[..3].iter().all(u8::is_ascii_digit) {
        return Err(TransportError::FtpProtocol("FTP 响应代码无效".to_owned()));
    }
    let code = u16::from(bytes[0] - b'0') * 100
        + u16::from(bytes[1] - b'0') * 10
        + u16::from(bytes[2] - b'0');
    let separator = bytes[3];
    if !matches!(separator, b' ' | b'-') {
        return Err(TransportError::FtpProtocol("FTP 响应分隔符无效".to_owned()));
    }
    let mut lines = vec![first[4..].to_owned()];
    let mut total_bytes = first.len();
    if separator == b'-' {
        loop {
            if lines.len() >= MAX_FTP_RESPONSE_LINES {
                return Err(TransportError::FtpProtocol(
                    "FTP 多行响应行数超过上限".to_owned(),
                ));
            }
            let line = read_control_line(stream).await?;
            total_bytes = total_bytes.saturating_add(line.len());
            if total_bytes > MAX_FTP_RESPONSE_BYTES {
                return Err(TransportError::FtpProtocol(
                    "FTP 多行响应超过大小上限".to_owned(),
                ));
            }
            let line_bytes = line.as_bytes();
            if line_bytes.len() >= 4
                && line_bytes[..3].iter().all(u8::is_ascii_digit)
                && matches!(line_bytes[3], b' ' | b'-')
            {
                let line_code = u16::from(line_bytes[0] - b'0') * 100
                    + u16::from(line_bytes[1] - b'0') * 10
                    + u16::from(line_bytes[2] - b'0');
                if line_code != code {
                    return Err(TransportError::FtpProtocol(
                        "FTP 多行响应代码不一致".to_owned(),
                    ));
                }
                lines.push(line[4..].to_owned());
                if line_bytes[3] == b' ' {
                    break;
                }
            } else {
                lines.push(line);
            }
        }
    }
    Ok(FtpResponse { code, lines })
}

async fn read_control_line(stream: &mut ControlStream) -> Result<String, TransportError> {
    let mut bytes = Vec::new();
    loop {
        let byte = stream
            .read_byte()
            .await
            .map_err(|error| TransportError::FtpIo(error.to_string()))?;
        if byte == b'\r' {
            let next = stream
                .read_byte()
                .await
                .map_err(|error| TransportError::FtpIo(error.to_string()))?;
            if next != b'\n' {
                return Err(TransportError::FtpProtocol(
                    "FTP 响应行缺少 CRLF".to_owned(),
                ));
            }
            break;
        }
        if byte == b'\n' {
            return Err(TransportError::FtpProtocol("FTP 响应行缺少 CR".to_owned()));
        }
        if bytes.len() >= MAX_FTP_RESPONSE_LINE_BYTES {
            return Err(TransportError::FtpProtocol(
                "FTP 响应行超过大小上限".to_owned(),
            ));
        }
        bytes.push(byte);
    }
    let line = String::from_utf8(bytes)
        .map_err(|_| TransportError::FtpProtocol("FTP 响应不是有效 UTF-8".to_owned()))?;
    if line
        .chars()
        .any(|character| character == '\0' || (character.is_control() && character != '\t'))
    {
        return Err(TransportError::FtpProtocol(
            "FTP 响应包含控制字符".to_owned(),
        ));
    }
    Ok(line)
}

#[allow(deprecated)]
fn build_tls_config(config: &FtpConfig) -> Result<Arc<ClientConfig>, TransportError> {
    let mut roots = RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    let mut added = 0usize;
    for certificate in native.certs {
        if roots.add(certificate).is_ok() {
            added += 1;
        }
    }
    for certificate in &config.extra_root_certificates {
        roots
            .add(CertificateDer::from(certificate.clone()))
            .map_err(|_| TransportError::FtpTls)?;
        added += 1;
    }
    if added == 0 {
        return Err(TransportError::FtpTls);
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| TransportError::FtpTls)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

pub fn normalize_ftp_path(path: &str) -> Result<String, TransportError> {
    if path.is_empty() || path.len() > MAX_FTP_PATH_BYTES || path.chars().any(char::is_control) {
        return Err(TransportError::FtpInvalidPath);
    }
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if let Some(last) = parts.last()
                    && *last != ".."
                {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if absolute {
        if parts.is_empty() {
            Ok("/".to_owned())
        } else {
            Ok(format!("/{}", parts.join("/")))
        }
    } else if parts.is_empty() {
        Ok(".".to_owned())
    } else {
        Ok(parts.join("/"))
    }
}

fn parse_epsv_port(response: &FtpResponse) -> Result<u16, TransportError> {
    let line = response
        .lines
        .last()
        .ok_or_else(|| TransportError::FtpProtocol("FTP EPSV 响应为空".to_owned()))?;
    let start = line
        .find('(')
        .ok_or_else(|| TransportError::FtpProtocol("FTP EPSV 响应无效".to_owned()))?;
    let end = line[start + 1..]
        .find(')')
        .map(|offset| start + 1 + offset)
        .ok_or_else(|| TransportError::FtpProtocol("FTP EPSV 响应无效".to_owned()))?;
    let inner = &line[start + 1..end];
    let mut chars = inner.chars();
    let delimiter = chars
        .next()
        .ok_or_else(|| TransportError::FtpProtocol("FTP EPSV 响应无效".to_owned()))?;
    if !('!'..='~').contains(&delimiter) {
        return Err(TransportError::FtpProtocol("FTP EPSV 响应无效".to_owned()));
    }
    let parts = inner.split(delimiter).collect::<Vec<_>>();
    if parts.len() != 5
        || !parts[0].is_empty()
        || !parts[1].is_empty()
        || !parts[2].is_empty()
        || !parts[4].is_empty()
        || parts[3].is_empty()
        || !parts[3].bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(TransportError::FtpProtocol("FTP EPSV 响应无效".to_owned()));
    }
    let port = parts[3]
        .parse::<u16>()
        .map_err(|_| TransportError::FtpProtocol("FTP EPSV 端口无效".to_owned()))?;
    if port == 0 {
        return Err(TransportError::FtpProtocol("FTP EPSV 端口无效".to_owned()));
    }
    Ok(port)
}

fn parse_pasv_port(response: &FtpResponse) -> Result<u16, TransportError> {
    let line = response
        .lines
        .last()
        .ok_or_else(|| TransportError::FtpProtocol("FTP PASV 响应为空".to_owned()))?;
    let start = line
        .find('(')
        .ok_or_else(|| TransportError::FtpProtocol("FTP PASV 响应无效".to_owned()))?;
    let end = line[start + 1..]
        .find(')')
        .map(|offset| start + 1 + offset)
        .ok_or_else(|| TransportError::FtpProtocol("FTP PASV 响应无效".to_owned()))?;
    let parts = line[start + 1..end]
        .split(',')
        .map(str::trim)
        .map(|part| {
            part.parse::<u8>()
                .map_err(|_| TransportError::FtpProtocol("FTP PASV 响应无效".to_owned()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if parts.len() != 6 {
        return Err(TransportError::FtpProtocol("FTP PASV 响应无效".to_owned()));
    }
    let port = u16::from(parts[4]) * 256 + u16::from(parts[5]);
    if port == 0 {
        return Err(TransportError::FtpProtocol("FTP PASV 端口无效".to_owned()));
    }
    Ok(port)
}

fn parse_quoted_path_response(response: &FtpResponse) -> Result<String, TransportError> {
    let line = response
        .lines
        .first()
        .map(String::as_str)
        .unwrap_or_default()
        .trim();
    let mut chars = line.chars().peekable();
    if chars.next() != Some('"') {
        return Err(TransportError::FtpProtocol("FTP 路径响应无效".to_owned()));
    }
    let mut path = String::new();
    let mut closed = false;
    while let Some(character) = chars.next() {
        if character == '"' {
            if chars.peek() == Some(&'"') {
                chars.next();
                path.push('"');
            } else {
                closed = true;
                break;
            }
        } else if character.is_control() {
            return Err(TransportError::FtpProtocol("FTP 路径响应无效".to_owned()));
        } else {
            path.push(character);
        }
    }
    if !closed || path.is_empty() {
        return Err(TransportError::FtpProtocol("FTP 路径响应无效".to_owned()));
    }
    Ok(path)
}

fn parse_u64_response(
    response: &FtpResponse,
    invalid: &'static str,
) -> Result<u64, TransportError> {
    response
        .lines
        .last()
        .map(|line| line.trim())
        .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| TransportError::FtpProtocol(invalid.to_owned()))
}

fn valid_mdtm(value: &str) -> bool {
    let (base, fraction) = match value.split_once('.') {
        Some((base, fraction)) => (base, Some(fraction)),
        None => (value, None),
    };
    base.len() == 14
        && base.bytes().all(|byte| byte.is_ascii_digit())
        && fraction.is_none_or(|fraction| {
            !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn parse_mlsd_listing(bytes: &[u8]) -> Result<Vec<FtpEntry>, TransportError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| TransportError::FtpProtocol("FTP MLSD 列表不是有效 UTF-8".to_owned()))?;
    let mut entries = Vec::new();
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if !raw_line.is_empty() && !raw_line.ends_with('\r') {
            return Err(TransportError::FtpProtocol(
                "FTP MLSD 列表行缺少 CRLF".to_owned(),
            ));
        }
        if line.is_empty() {
            continue;
        }
        if entries.len() >= MAX_FTP_DIRECTORY_ENTRIES {
            return Err(TransportError::FtpProtocol(
                "FTP MLSD 列表条目超过上限".to_owned(),
            ));
        }
        let (facts_raw, name) = line
            .split_once(' ')
            .ok_or_else(|| TransportError::FtpProtocol("FTP MLSD 行无效".to_owned()))?;
        if name.is_empty() || name.len() > MAX_FTP_PATH_BYTES || name.chars().any(char::is_control)
        {
            return Err(TransportError::FtpProtocol("FTP MLSD 名称无效".to_owned()));
        }
        let mut kind = FtpEntryKind::Other;
        let mut size = None;
        let mut modified = None;
        for fact in facts_raw.split(';').filter(|fact| !fact.is_empty()) {
            let Some((key, value)) = fact.split_once('=') else {
                return Err(TransportError::FtpProtocol("FTP MLSD 事实无效".to_owned()));
            };
            if key.eq_ignore_ascii_case("type") {
                kind = match value.to_ascii_lowercase().as_str() {
                    "file" => FtpEntryKind::File,
                    "dir" | "cdir" | "pdir" => FtpEntryKind::Directory,
                    "os.unix=symlink" | "link" => FtpEntryKind::Link,
                    _ => FtpEntryKind::Other,
                };
            } else if key.eq_ignore_ascii_case("size") {
                size =
                    Some(value.parse::<u64>().map_err(|_| {
                        TransportError::FtpProtocol("FTP MLSD 大小无效".to_owned())
                    })?);
            } else if key.eq_ignore_ascii_case("modify") {
                if !valid_mdtm(value) {
                    return Err(TransportError::FtpProtocol("FTP MLSD 时间无效".to_owned()));
                }
                modified = Some(value.to_owned());
            }
        }
        entries.push(FtpEntry {
            name: name.to_owned(),
            kind,
            size,
            modified,
        });
    }
    Ok(entries)
}

fn parse_unix_listing(bytes: &[u8]) -> Result<Vec<FtpEntry>, TransportError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| TransportError::FtpProtocol("FTP LIST 列表不是有效 UTF-8".to_owned()))?;
    let mut entries = Vec::new();
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() || line.starts_with("total ") {
            continue;
        }
        if entries.len() >= MAX_FTP_DIRECTORY_ENTRIES {
            return Err(TransportError::FtpProtocol(
                "FTP LIST 列表条目超过上限".to_owned(),
            ));
        }
        let mut fields = Vec::new();
        let mut remainder = line;
        for _ in 0..8 {
            let trimmed = remainder.trim_start();
            let Some(split) = trimmed.find(char::is_whitespace) else {
                fields.clear();
                break;
            };
            fields.push(&trimmed[..split]);
            remainder = &trimmed[split..];
        }
        if fields.len() != 8 {
            continue;
        }
        let permissions = fields[0];
        let Some(first) = permissions.chars().next() else {
            continue;
        };
        if !matches!(first, 'd' | '-' | 'l') {
            continue;
        }
        let kind = match first {
            'd' => FtpEntryKind::Directory,
            'l' => FtpEntryKind::Link,
            '-' => FtpEntryKind::File,
            _ => FtpEntryKind::Other,
        };
        let size = fields[4].parse::<u64>().ok();
        let modified = Some(format!("{} {} {}", fields[5], fields[6], fields[7]));
        let mut name = remainder.trim();
        if kind == FtpEntryKind::Link
            && let Some((link_name, _)) = name.split_once(" -> ")
        {
            name = link_name;
        }
        if name.is_empty() || name.len() > MAX_FTP_PATH_BYTES || name.chars().any(char::is_control)
        {
            continue;
        }
        entries.push(FtpEntry {
            name: name.to_owned(),
            kind,
            size,
            modified,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::net::SocketAddr;
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio::net::TcpListener;
    use tokio::sync::Notify;
    use tokio::task::JoinSet;
    use tokio_rustls::TlsAcceptor;

    use super::*;

    const TEST_CA_DER: &[u8] = &[
        0x30, 0x82, 0x01, 0xa6, 0x30, 0x82, 0x01, 0x4d, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x14,
        0x59, 0x53, 0x8f, 0x51, 0xda, 0x87, 0x89, 0x03, 0xa6, 0x44, 0xa8, 0x66, 0x13, 0xe4, 0x52,
        0x25, 0x88, 0x38, 0x5a, 0xf3, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04,
        0x03, 0x02, 0x30, 0x20, 0x31, 0x1e, 0x30, 0x1c, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x15,
        0x4f, 0x72, 0x62, 0x69, 0x74, 0x44, 0x65, 0x73, 0x6b, 0x20, 0x46, 0x54, 0x50, 0x20, 0x54,
        0x65, 0x73, 0x74, 0x20, 0x43, 0x41, 0x30, 0x20, 0x17, 0x0d, 0x32, 0x37, 0x30, 0x31, 0x30,
        0x31, 0x31, 0x39, 0x33, 0x30, 0x31, 0x32, 0x5a, 0x18, 0x0f, 0x32, 0x31, 0x32, 0x36, 0x31,
        0x32, 0x30, 0x38, 0x31, 0x39, 0x33, 0x30, 0x31, 0x32, 0x5a, 0x30, 0x20, 0x31, 0x1e, 0x30,
        0x1c, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x15, 0x4f, 0x72, 0x62, 0x69, 0x74, 0x44, 0x65,
        0x73, 0x6b, 0x20, 0x46, 0x54, 0x50, 0x20, 0x54, 0x65, 0x73, 0x74, 0x20, 0x43, 0x41, 0x30,
        0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
        0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04, 0xd3, 0x70, 0xbc, 0xe3,
        0x57, 0x87, 0x56, 0x46, 0x70, 0x24, 0x9c, 0xc3, 0xaf, 0xb2, 0xdc, 0xb2, 0x8e, 0x70, 0xe0,
        0xdf, 0x8b, 0xc3, 0x24, 0x5a, 0x39, 0xdb, 0x00, 0xd4, 0x28, 0x71, 0x4b, 0x35, 0xf5, 0x8a,
        0xa9, 0x26, 0xd5, 0x1e, 0x3f, 0x48, 0x66, 0x73, 0xed, 0x0d, 0xd2, 0x7c, 0xab, 0x5c, 0xba,
        0x70, 0xea, 0x4c, 0x48, 0x8d, 0xcf, 0x64, 0xf6, 0x36, 0x63, 0xee, 0xf5, 0x5e, 0x8b, 0x85,
        0xa3, 0x63, 0x30, 0x61, 0x30, 0x1d, 0x06, 0x03, 0x55, 0x1d, 0x0e, 0x04, 0x16, 0x04, 0x14,
        0xa6, 0xe2, 0x9f, 0x2f, 0xcc, 0x4b, 0x5e, 0x84, 0xe0, 0x52, 0x54, 0x83, 0xea, 0x14, 0xc5,
        0x21, 0xa3, 0x08, 0x02, 0x1f, 0x30, 0x1f, 0x06, 0x03, 0x55, 0x1d, 0x23, 0x04, 0x18, 0x30,
        0x16, 0x80, 0x14, 0xa6, 0xe2, 0x9f, 0x2f, 0xcc, 0x4b, 0x5e, 0x84, 0xe0, 0x52, 0x54, 0x83,
        0xea, 0x14, 0xc5, 0x21, 0xa3, 0x08, 0x02, 0x1f, 0x30, 0x0f, 0x06, 0x03, 0x55, 0x1d, 0x13,
        0x01, 0x01, 0xff, 0x04, 0x05, 0x30, 0x03, 0x01, 0x01, 0xff, 0x30, 0x0e, 0x06, 0x03, 0x55,
        0x1d, 0x0f, 0x01, 0x01, 0xff, 0x04, 0x04, 0x03, 0x02, 0x01, 0x06, 0x30, 0x0a, 0x06, 0x08,
        0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02, 0x03, 0x47, 0x00, 0x30, 0x44, 0x02, 0x20,
        0x19, 0x40, 0x39, 0xb8, 0xe2, 0x21, 0xea, 0x50, 0x67, 0xe0, 0xd2, 0x67, 0x20, 0x22, 0x2c,
        0xec, 0x06, 0x2b, 0x56, 0xff, 0x74, 0x12, 0x31, 0xac, 0x69, 0xb8, 0x10, 0x93, 0xe0, 0x9f,
        0x04, 0x6d, 0x02, 0x20, 0x6d, 0xe2, 0x5b, 0xf4, 0x63, 0x57, 0x4c, 0x10, 0x93, 0xdf, 0x26,
        0x49, 0x97, 0x77, 0x69, 0xbf, 0xa4, 0x4c, 0x0a, 0x4c, 0xc2, 0x71, 0x6a, 0x7e, 0xe8, 0x71,
        0x8a, 0x01, 0xe6, 0x63, 0x1d, 0x6f,
    ];

    const TEST_SERVER_CERT_DER: &[u8] = &[
        0x30, 0x82, 0x01, 0xcb, 0x30, 0x82, 0x01, 0x71, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x14,
        0x36, 0xd2, 0xa3, 0x4e, 0x0f, 0x5e, 0xf8, 0x57, 0xd9, 0x31, 0x0f, 0x1d, 0xaa, 0xf2, 0xb5,
        0x9a, 0xd3, 0x9e, 0x78, 0x84, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04,
        0x03, 0x02, 0x30, 0x20, 0x31, 0x1e, 0x30, 0x1c, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x15,
        0x4f, 0x72, 0x62, 0x69, 0x74, 0x44, 0x65, 0x73, 0x6b, 0x20, 0x46, 0x54, 0x50, 0x20, 0x54,
        0x65, 0x73, 0x74, 0x20, 0x43, 0x41, 0x30, 0x20, 0x17, 0x0d, 0x32, 0x37, 0x30, 0x31, 0x30,
        0x31, 0x31, 0x39, 0x33, 0x30, 0x31, 0x32, 0x5a, 0x18, 0x0f, 0x32, 0x31, 0x32, 0x36, 0x31,
        0x32, 0x30, 0x38, 0x31, 0x39, 0x33, 0x30, 0x31, 0x32, 0x5a, 0x30, 0x14, 0x31, 0x12, 0x30,
        0x10, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x09, 0x31, 0x32, 0x37, 0x2e, 0x30, 0x2e, 0x30,
        0x2e, 0x31, 0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01,
        0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04, 0x08,
        0xb1, 0xfe, 0xbb, 0x0e, 0xf4, 0x83, 0xad, 0x4a, 0x11, 0xbd, 0xec, 0x51, 0xdb, 0x9b, 0x27,
        0x4c, 0xc8, 0xf9, 0x9a, 0xa0, 0xd9, 0x9b, 0xfb, 0xa9, 0x7e, 0x08, 0xb6, 0xcc, 0x30, 0x88,
        0x37, 0x9b, 0x27, 0x3d, 0xba, 0x2e, 0x45, 0x22, 0x57, 0xb3, 0x4c, 0x68, 0xdb, 0x4e, 0x06,
        0x98, 0x33, 0x32, 0xa5, 0xb5, 0x5b, 0x0a, 0x8f, 0x6d, 0x61, 0x1b, 0x6f, 0x59, 0x66, 0x26,
        0xc7, 0x54, 0xc2, 0xa3, 0x81, 0x92, 0x30, 0x81, 0x8f, 0x30, 0x0c, 0x06, 0x03, 0x55, 0x1d,
        0x13, 0x01, 0x01, 0xff, 0x04, 0x02, 0x30, 0x00, 0x30, 0x0e, 0x06, 0x03, 0x55, 0x1d, 0x0f,
        0x01, 0x01, 0xff, 0x04, 0x04, 0x03, 0x02, 0x05, 0xa0, 0x30, 0x13, 0x06, 0x03, 0x55, 0x1d,
        0x25, 0x04, 0x0c, 0x30, 0x0a, 0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01,
        0x30, 0x1a, 0x06, 0x03, 0x55, 0x1d, 0x11, 0x04, 0x13, 0x30, 0x11, 0x87, 0x04, 0x7f, 0x00,
        0x00, 0x01, 0x82, 0x09, 0x6c, 0x6f, 0x63, 0x61, 0x6c, 0x68, 0x6f, 0x73, 0x74, 0x30, 0x1d,
        0x06, 0x03, 0x55, 0x1d, 0x0e, 0x04, 0x16, 0x04, 0x14, 0x10, 0x89, 0xdc, 0x0a, 0x92, 0xc3,
        0x9c, 0xc5, 0x2a, 0x49, 0xe4, 0x28, 0xb9, 0xdd, 0x20, 0x16, 0x4c, 0xac, 0xe9, 0xa1, 0x30,
        0x1f, 0x06, 0x03, 0x55, 0x1d, 0x23, 0x04, 0x18, 0x30, 0x16, 0x80, 0x14, 0xa6, 0xe2, 0x9f,
        0x2f, 0xcc, 0x4b, 0x5e, 0x84, 0xe0, 0x52, 0x54, 0x83, 0xea, 0x14, 0xc5, 0x21, 0xa3, 0x08,
        0x02, 0x1f, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02, 0x03,
        0x48, 0x00, 0x30, 0x45, 0x02, 0x21, 0x00, 0xd6, 0xbc, 0x90, 0x92, 0x33, 0x1b, 0xb7, 0x30,
        0xdb, 0x6d, 0xb0, 0x66, 0x30, 0x1a, 0x43, 0xe2, 0x35, 0x64, 0x99, 0x9f, 0x67, 0x1f, 0x56,
        0x76, 0xb6, 0x15, 0x80, 0x9a, 0x4c, 0x08, 0xea, 0x06, 0x02, 0x20, 0x7d, 0xea, 0x98, 0x68,
        0x1f, 0xe0, 0xd2, 0x72, 0xc1, 0xf1, 0x0e, 0x69, 0x56, 0x3e, 0x4b, 0xc0, 0xb0, 0x80, 0x56,
        0xb8, 0x1c, 0xbb, 0x21, 0xe8, 0x29, 0xbe, 0x83, 0x0a, 0xd6, 0x4d, 0xb7, 0x75,
    ];

    const TEST_SERVER_KEY_DER: &[u8] = &[
        0x30, 0x81, 0x87, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d,
        0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x04, 0x6d, 0x30,
        0x6b, 0x02, 0x01, 0x01, 0x04, 0x20, 0x9c, 0x8a, 0x24, 0x86, 0x99, 0xa5, 0x64, 0xd6, 0x99,
        0xa2, 0x34, 0xed, 0x02, 0x9c, 0x2b, 0x86, 0x3d, 0xdb, 0x8a, 0x93, 0x8b, 0x5b, 0xec, 0x1b,
        0xde, 0x75, 0xb6, 0xa9, 0x45, 0xfe, 0x9e, 0xb4, 0xa1, 0x44, 0x03, 0x42, 0x00, 0x04, 0x08,
        0xb1, 0xfe, 0xbb, 0x0e, 0xf4, 0x83, 0xad, 0x4a, 0x11, 0xbd, 0xec, 0x51, 0xdb, 0x9b, 0x27,
        0x4c, 0xc8, 0xf9, 0x9a, 0xa0, 0xd9, 0x9b, 0xfb, 0xa9, 0x7e, 0x08, 0xb6, 0xcc, 0x30, 0x88,
        0x37, 0x9b, 0x27, 0x3d, 0xba, 0x2e, 0x45, 0x22, 0x57, 0xb3, 0x4c, 0x68, 0xdb, 0x4e, 0x06,
        0x98, 0x33, 0x32, 0xa5, 0xb5, 0x5b, 0x0a, 0x8f, 0x6d, 0x61, 0x1b, 0x6f, 0x59, 0x66, 0x26,
        0xc7, 0x54, 0xc2,
    ];

    #[derive(Clone)]
    struct MockBehavior {
        username: String,
        password: String,
        tls: bool,
        epsv_unsupported: bool,
        mlsd_unsupported: bool,
        retr_chunk_delay: Duration,
        stor_chunk_delay: Duration,
        stor_started: Option<Arc<Notify>>,
        retr_started: Option<Arc<Notify>>,
    }

    impl Default for MockBehavior {
        fn default() -> Self {
            Self {
                username: "user".to_owned(),
                password: "secret".to_owned(),
                tls: false,
                epsv_unsupported: false,
                mlsd_unsupported: false,
                retr_chunk_delay: Duration::ZERO,
                stor_chunk_delay: Duration::ZERO,
                stor_started: None,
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
        state: Arc<StdMutex<MockFs>>,
        cancel: CancellationToken,
        tls_cert_der: Option<Vec<u8>>,
        tls_control: Arc<AtomicBool>,
        tls_data: Arc<AtomicBool>,
        commands: Arc<StdMutex<Vec<String>>>,
    }

    impl Drop for MockFtpServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    impl MockFtpServer {
        async fn start(behavior: MockBehavior) -> Self {
            let state = Arc::new(StdMutex::new(MockFs::default()));
            {
                let mut fs = state.lock().expect("mock fs");
                fs.dirs.insert("/".to_owned());
            }
            let (tls_acceptor, tls_cert_der) = if behavior.tls {
                let acceptor = test_tls_acceptor();
                (Some(acceptor), Some(TEST_CA_DER.to_vec()))
            } else {
                (None, None)
            };
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind mock ftp");
            let address = listener.local_addr().expect("mock ftp addr");
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let tls_control = Arc::new(AtomicBool::new(false));
            let tls_data = Arc::new(AtomicBool::new(false));
            let commands = Arc::new(StdMutex::new(Vec::new()));
            let task_state = Arc::clone(&state);
            let task_behavior = behavior;
            let task_tls_control = Arc::clone(&tls_control);
            let task_tls_data = Arc::clone(&tls_data);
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
                                let behavior = task_behavior.clone();
                                let tls_acceptor = tls_acceptor.clone();
                                let tls_control = Arc::clone(&task_tls_control);
                                let tls_data = Arc::clone(&task_tls_data);
                                let commands = Arc::clone(&task_commands);
                                tasks.spawn(async move {
                                    let control = ServerControlStream::Plain(socket);
                                    let _ = handle_ftp_connection(
                                        control,
                                        state,
                                        behavior,
                                        tls_acceptor,
                                        tls_control,
                                        tls_data,
                                        commands,
                                    )
                                    .await;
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
                cancel,
                tls_cert_der,
                tls_control,
                tls_data,
                commands,
            }
        }

        async fn start_tls(behavior: MockBehavior) -> Self {
            Self::start(MockBehavior {
                tls: true,
                ..behavior
            })
            .await
        }

        fn seed_dir(&self, path: &str) {
            let path = normalize_ftp_path(path).expect("path");
            let mut fs = self.state.lock().expect("mock fs");
            ensure_dir(&mut fs, &path);
        }

        fn seed_file(&self, path: &str, data: &[u8], modified: &str) {
            let path = normalize_ftp_path(path).expect("path");
            let mut fs = self.state.lock().expect("mock fs");
            if let Some((parent, _)) = path.rsplit_once('/') {
                let parent = if parent.is_empty() { "/" } else { parent };
                ensure_dir(&mut fs, parent);
            }
            fs.files.insert(path.clone(), data.to_vec());
            fs.modified.insert(path, modified.to_owned());
        }

        fn file(&self, path: &str) -> Option<Vec<u8>> {
            self.state
                .lock()
                .expect("mock fs")
                .files
                .get(&normalize_ftp_path(path).expect("path"))
                .cloned()
        }

        fn has_file(&self, path: &str) -> bool {
            self.file(path).is_some()
        }
    }

    fn ensure_dir(fs: &mut MockFs, path: &str) {
        if path == "/" || path.is_empty() {
            fs.dirs.insert("/".to_owned());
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
            fs.dirs.insert(current.clone());
        }
    }

    #[allow(deprecated)]
    fn test_tls_acceptor() -> TlsAcceptor {
        let certificate = CertificateDer::from(TEST_SERVER_CERT_DER.to_vec());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(TEST_SERVER_KEY_DER.to_vec()));
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .expect("server tls config");
        TlsAcceptor::from(Arc::new(config))
    }

    enum ServerControlStream {
        Plain(TcpStream),
        Tls(Box<tokio_rustls::server::TlsStream<TcpStream>>),
    }

    impl ServerControlStream {
        async fn read_byte(&mut self) -> std::io::Result<u8> {
            let mut byte = [0_u8; 1];
            match self {
                Self::Plain(stream) => stream.read_exact(&mut byte).await.map(|_| byte[0]),
                Self::Tls(stream) => stream.read_exact(&mut byte).await.map(|_| byte[0]),
            }
        }

        async fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            match self {
                Self::Plain(stream) => stream.write_all(bytes).await,
                Self::Tls(stream) => stream.write_all(bytes).await,
            }
        }

        async fn read_line(&mut self) -> std::io::Result<Option<String>> {
            let mut bytes = Vec::new();
            loop {
                match self.read_byte().await {
                    Ok(b'\n') => break,
                    Ok(byte) => {
                        if byte != b'\r' {
                            bytes.push(byte);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                        if bytes.is_empty() {
                            return Ok(None);
                        }
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
        }
    }

    enum ServerDataStream {
        Plain(TcpStream),
        Tls(Box<tokio_rustls::server::TlsStream<TcpStream>>),
    }

    impl ServerDataStream {
        async fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            match self {
                Self::Plain(stream) => stream.read(buffer).await,
                Self::Tls(stream) => stream.read(buffer).await,
            }
        }

        async fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            match self {
                Self::Plain(stream) => stream.write_all(bytes).await,
                Self::Tls(stream) => stream.write_all(bytes).await,
            }
        }

        async fn shutdown(&mut self) -> std::io::Result<()> {
            match self {
                Self::Plain(stream) => stream.shutdown().await,
                Self::Tls(stream) => stream.shutdown().await,
            }
        }
    }

    async fn send_reply(
        stream: &mut ServerControlStream,
        code: u16,
        text: &str,
    ) -> std::io::Result<()> {
        stream
            .write_all(format!("{code} {text}\r\n").as_bytes())
            .await
    }

    async fn handle_ftp_connection(
        mut stream: ServerControlStream,
        state: Arc<StdMutex<MockFs>>,
        behavior: MockBehavior,
        tls_acceptor: Option<TlsAcceptor>,
        tls_control: Arc<AtomicBool>,
        tls_data: Arc<AtomicBool>,
        commands: Arc<StdMutex<Vec<String>>>,
    ) -> Result<(), std::io::Error> {
        send_reply(&mut stream, 220, "OrbitDesk mock FTP ready").await?;
        let mut cwd = "/".to_owned();
        let mut data_task: Option<tokio::task::JoinHandle<Option<ServerDataStream>>> = None;
        let mut data_protected = false;
        let mut authenticated = false;
        let mut pending_user = false;
        let mut rename_from: Option<String> = None;
        let mut tls_active = false;
        loop {
            let Some(line) = stream.read_line().await? else {
                break;
            };
            if line.is_empty() {
                continue;
            }
            if let Ok(mut recorded) = commands.lock() {
                recorded.push(line.clone());
            }
            let (command, argument) = match line.split_once(' ') {
                Some((command, argument)) => (command.to_ascii_uppercase(), argument.to_owned()),
                None => (line.to_ascii_uppercase(), String::new()),
            };
            if !authenticated
                && !matches!(
                    command.as_str(),
                    "AUTH" | "USER" | "PASS" | "FEAT" | "PBSZ" | "PROT" | "QUIT"
                )
            {
                send_reply(&mut stream, 530, "Please login with USER and PASS").await?;
                continue;
            }
            match command.as_str() {
                "AUTH" if argument.eq_ignore_ascii_case("TLS") => {
                    if !behavior.tls {
                        send_reply(&mut stream, 502, "AUTH TLS not configured").await?;
                        continue;
                    }
                    if tls_active {
                        send_reply(&mut stream, 503, "Already using TLS").await?;
                        continue;
                    }
                    let Some(acceptor) = tls_acceptor.clone() else {
                        send_reply(&mut stream, 502, "TLS unavailable").await?;
                        continue;
                    };
                    send_reply(&mut stream, 234, "AUTH TLS accepted").await?;
                    let plain = match stream {
                        ServerControlStream::Plain(socket) => socket,
                        ServerControlStream::Tls(_) => {
                            return Err(std::io::Error::other("duplicate TLS upgrade"));
                        }
                    };
                    match acceptor.accept(plain).await {
                        Ok(tls) => {
                            stream = ServerControlStream::Tls(Box::new(tls));
                            tls_active = true;
                            tls_control.store(true, Ordering::SeqCst);
                        }
                        Err(_) => break,
                    }
                }
                "USER" => {
                    pending_user = argument == behavior.username;
                    if pending_user {
                        send_reply(&mut stream, 331, "Password required").await?;
                    } else {
                        send_reply(&mut stream, 530, "Login incorrect").await?;
                    }
                }
                "PASS" => {
                    if pending_user && argument == behavior.password {
                        authenticated = true;
                        pending_user = false;
                        send_reply(&mut stream, 230, "Login successful").await?;
                    } else {
                        pending_user = false;
                        send_reply(&mut stream, 530, "Login incorrect").await?;
                    }
                }
                "FEAT" => {
                    let mut features = vec![
                        "SIZE".to_owned(),
                        "MDTM".to_owned(),
                        "EPSV".to_owned(),
                        "PASV".to_owned(),
                        "PBSZ".to_owned(),
                        "PROT".to_owned(),
                    ];
                    if !behavior.mlsd_unsupported {
                        features.insert(0, "MLSD".to_owned());
                    }
                    if behavior.tls {
                        features.push("AUTH TLS".to_owned());
                    }
                    let mut response = String::from("211-Features:\r\n");
                    for feature in features {
                        response.push_str(&format!(" {feature}\r\n"));
                    }
                    response.push_str("211 End\r\n");
                    stream.write_all(response.as_bytes()).await?;
                }
                "PBSZ" => {
                    if tls_active {
                        send_reply(&mut stream, 200, "PBSZ=0").await?;
                    } else {
                        send_reply(&mut stream, 503, "PBSZ requires TLS").await?;
                    }
                }
                "PROT" => {
                    if !tls_active {
                        send_reply(&mut stream, 503, "PROT requires TLS").await?;
                    } else if argument.eq_ignore_ascii_case("P") {
                        data_protected = true;
                        send_reply(&mut stream, 200, "PROT P").await?;
                    } else if argument.eq_ignore_ascii_case("C") {
                        data_protected = false;
                        send_reply(&mut stream, 200, "PROT C").await?;
                    } else {
                        send_reply(&mut stream, 536, "Unsupported protection level").await?;
                    }
                }
                "TYPE" => {
                    send_reply(&mut stream, 200, "Type set").await?;
                }
                "PWD" => {
                    send_reply(
                        &mut stream,
                        257,
                        &format!("\"{}\" is current directory", cwd.replace('"', "\"\"")),
                    )
                    .await?;
                }
                "CWD" => {
                    let path = resolve_mock_path(&cwd, &argument);
                    let exists = state
                        .lock()
                        .map(|fs| fs.dirs.contains(&path))
                        .unwrap_or(false);
                    if exists {
                        cwd = path;
                        send_reply(&mut stream, 250, "Directory changed").await?;
                    } else {
                        send_reply(&mut stream, 550, "Directory unavailable").await?;
                    }
                }
                "SIZE" => {
                    let path = resolve_mock_path(&cwd, &argument);
                    let size = state
                        .lock()
                        .ok()
                        .and_then(|fs| fs.files.get(&path).map(Vec::len));
                    match size {
                        Some(size) => send_reply(&mut stream, 213, &size.to_string()).await?,
                        None => send_reply(&mut stream, 550, "File unavailable").await?,
                    }
                }
                "MDTM" => {
                    let path = resolve_mock_path(&cwd, &argument);
                    let modified = state.lock().ok().and_then(|fs| {
                        fs.files.get(&path)?;
                        Some(
                            fs.modified
                                .get(&path)
                                .cloned()
                                .unwrap_or_else(|| "20240102030405".to_owned()),
                        )
                    });
                    match modified {
                        Some(modified) => send_reply(&mut stream, 213, &modified).await?,
                        None => send_reply(&mut stream, 550, "File unavailable").await?,
                    }
                }
                "EPSV" | "PASV" => {
                    clear_data_task(&mut data_task).await;
                    if command == "EPSV" && behavior.epsv_unsupported {
                        send_reply(&mut stream, 502, "EPSV not supported").await?;
                        continue;
                    }
                    let listener = TcpListener::bind("127.0.0.1:0").await?;
                    let port = listener.local_addr()?.port();
                    let data_acceptor = if data_protected {
                        tls_acceptor.clone()
                    } else {
                        None
                    };
                    let tls_data_flag = Arc::clone(&tls_data);
                    data_task = Some(tokio::spawn(async move {
                        let accepted = timeout(Duration::from_secs(5), listener.accept()).await;
                        let Ok(Ok((socket, _))) = accepted else {
                            return None;
                        };
                        if let Some(acceptor) = data_acceptor {
                            match acceptor.accept(socket).await {
                                Ok(tls) => {
                                    tls_data_flag.store(true, Ordering::SeqCst);
                                    Some(ServerDataStream::Tls(Box::new(tls)))
                                }
                                Err(_) => None,
                            }
                        } else {
                            Some(ServerDataStream::Plain(socket))
                        }
                    }));
                    if command == "EPSV" {
                        send_reply(
                            &mut stream,
                            229,
                            &format!("Entering Extended Passive Mode (|||{port}|)"),
                        )
                        .await?;
                    } else {
                        send_reply(
                            &mut stream,
                            227,
                            &format!(
                                "Entering Passive Mode (127,0,0,1,{},{})",
                                port / 256,
                                port % 256
                            ),
                        )
                        .await?;
                    }
                }
                "MLSD" | "LIST" => {
                    if command == "MLSD" && behavior.mlsd_unsupported {
                        clear_data_task(&mut data_task).await;
                        send_reply(&mut stream, 500, "MLSD not understood").await?;
                        continue;
                    }
                    let target = resolve_mock_path(&cwd, &argument);
                    let is_dir = state
                        .lock()
                        .map(|fs| fs.dirs.contains(&target))
                        .unwrap_or(false);
                    if !is_dir {
                        clear_data_task(&mut data_task).await;
                        send_reply(&mut stream, 550, "Directory unavailable").await?;
                        continue;
                    }
                    let Some(task) = data_task.take() else {
                        send_reply(&mut stream, 425, "Use PASV or EPSV first").await?;
                        continue;
                    };
                    send_reply(&mut stream, 150, "Opening data connection").await?;
                    let Some(mut data) = task.await.ok().flatten() else {
                        send_reply(&mut stream, 425, "Could not open data connection").await?;
                        continue;
                    };
                    let listing = build_mock_listing(&state, &target, command == "MLSD");
                    let write_result = data.write_all(listing.as_bytes()).await;
                    let _ = data.shutdown().await;
                    if write_result.is_ok() {
                        send_reply(&mut stream, 226, "Transfer complete").await?;
                    } else {
                        send_reply(&mut stream, 426, "Transfer aborted").await?;
                    }
                }
                "RETR" => {
                    let target = resolve_mock_path(&cwd, &argument);
                    let data_bytes = state
                        .lock()
                        .ok()
                        .and_then(|fs| fs.files.get(&target).cloned());
                    let Some(data_bytes) = data_bytes else {
                        clear_data_task(&mut data_task).await;
                        send_reply(&mut stream, 550, "File unavailable").await?;
                        continue;
                    };
                    let Some(task) = data_task.take() else {
                        send_reply(&mut stream, 425, "Use PASV or EPSV first").await?;
                        continue;
                    };
                    send_reply(&mut stream, 150, "Opening data connection").await?;
                    let Some(mut data) = task.await.ok().flatten() else {
                        send_reply(&mut stream, 425, "Could not open data connection").await?;
                        continue;
                    };
                    let mut aborted = false;
                    for chunk in data_bytes.chunks(4096) {
                        if !behavior.retr_chunk_delay.is_zero() {
                            tokio::time::sleep(behavior.retr_chunk_delay).await;
                        }
                        if let Some(notify) = behavior.retr_started.as_ref() {
                            notify.notify_one();
                        }
                        if data.write_all(chunk).await.is_err() {
                            aborted = true;
                            break;
                        }
                    }
                    let _ = data.shutdown().await;
                    if aborted {
                        send_reply(&mut stream, 426, "Transfer aborted").await?;
                    } else {
                        send_reply(&mut stream, 226, "Transfer complete").await?;
                    }
                }
                "STOR" => {
                    let target = resolve_mock_path(&cwd, &argument);
                    let parent = parent_path(&target);
                    let parent_exists = state
                        .lock()
                        .map(|fs| fs.dirs.contains(&parent))
                        .unwrap_or(false);
                    if !parent_exists {
                        clear_data_task(&mut data_task).await;
                        send_reply(&mut stream, 550, "Directory unavailable").await?;
                        continue;
                    }
                    let Some(task) = data_task.take() else {
                        send_reply(&mut stream, 425, "Use PASV or EPSV first").await?;
                        continue;
                    };
                    send_reply(&mut stream, 150, "Opening data connection").await?;
                    let Some(mut data) = task.await.ok().flatten() else {
                        send_reply(&mut stream, 425, "Could not open data connection").await?;
                        continue;
                    };
                    let mut buffer = Vec::new();
                    let mut chunk = [0_u8; 4096];
                    let mut aborted = false;
                    loop {
                        match data.read(&mut chunk).await {
                            Ok(0) => break,
                            Ok(count) => {
                                if let Some(notify) = behavior.stor_started.as_ref() {
                                    notify.notify_one();
                                }
                                buffer.extend_from_slice(&chunk[..count]);
                                if !behavior.stor_chunk_delay.is_zero() {
                                    tokio::time::sleep(behavior.stor_chunk_delay).await;
                                }
                            }
                            Err(_) => {
                                aborted = true;
                                break;
                            }
                        }
                    }
                    let _ = data.shutdown().await;
                    if aborted {
                        send_reply(&mut stream, 426, "Transfer aborted").await?;
                    } else {
                        if let Ok(mut fs) = state.lock() {
                            fs.files.insert(target.clone(), buffer);
                            fs.modified
                                .entry(target)
                                .or_insert_with(|| "20240102030405".to_owned());
                        }
                        send_reply(&mut stream, 226, "Transfer complete").await?;
                    }
                }
                "MKD" => {
                    let target = resolve_mock_path(&cwd, &argument);
                    let parent = parent_path(&target);
                    let created = {
                        let mut fs = state.lock().expect("mock fs");
                        if fs.dirs.contains(&target)
                            || fs.files.contains_key(&target)
                            || !fs.dirs.contains(&parent)
                        {
                            false
                        } else {
                            fs.dirs.insert(target.clone());
                            true
                        }
                    };
                    if created {
                        send_reply(
                            &mut stream,
                            257,
                            &format!("\"{}\" created", target.replace('"', "\"\"")),
                        )
                        .await?;
                    } else {
                        send_reply(&mut stream, 550, "Cannot create directory").await?;
                    }
                }
                "RMD" => {
                    let target = resolve_mock_path(&cwd, &argument);
                    let removed = {
                        let mut fs = state.lock().expect("mock fs");
                        let prefix = format!("{target}/");
                        let empty = !fs.files.keys().any(|path| path.starts_with(&prefix))
                            && !fs.dirs.iter().any(|path| path.starts_with(&prefix));
                        if target == "/" || !fs.dirs.contains(&target) || !empty {
                            false
                        } else {
                            fs.dirs.remove(&target);
                            true
                        }
                    };
                    if removed {
                        send_reply(&mut stream, 250, "Directory removed").await?;
                    } else {
                        send_reply(&mut stream, 550, "Cannot remove directory").await?;
                    }
                }
                "DELE" => {
                    let target = resolve_mock_path(&cwd, &argument);
                    let removed = state
                        .lock()
                        .map(|mut fs| fs.files.remove(&target).is_some())
                        .unwrap_or(false);
                    if removed {
                        send_reply(&mut stream, 250, "File deleted").await?;
                    } else {
                        send_reply(&mut stream, 550, "File unavailable").await?;
                    }
                }
                "RNFR" => {
                    let target = resolve_mock_path(&cwd, &argument);
                    let exists = state
                        .lock()
                        .map(|fs| fs.files.contains_key(&target) || fs.dirs.contains(&target))
                        .unwrap_or(false);
                    if exists {
                        rename_from = Some(target);
                        send_reply(&mut stream, 350, "Ready for RNTO").await?;
                    } else {
                        send_reply(&mut stream, 550, "File unavailable").await?;
                    }
                }
                "RNTO" => {
                    let target = resolve_mock_path(&cwd, &argument);
                    let Some(source) = rename_from.take() else {
                        send_reply(&mut stream, 503, "RNFR required first").await?;
                        continue;
                    };
                    let renamed = {
                        let mut fs = state.lock().expect("mock fs");
                        if fs.files.contains_key(&target) || fs.dirs.contains(&target) {
                            false
                        } else if let Some(data) = fs.files.remove(&source) {
                            fs.files.insert(target.clone(), data);
                            if let Some(modified) = fs.modified.remove(&source) {
                                fs.modified.insert(target.clone(), modified);
                            }
                            true
                        } else if fs.dirs.contains(&source) {
                            let prefix = format!("{source}/");
                            let files = fs
                                .files
                                .keys()
                                .filter(|path| path.starts_with(&prefix))
                                .cloned()
                                .collect::<Vec<_>>();
                            for path in files {
                                if let Some(data) = fs.files.remove(&path) {
                                    fs.files
                                        .insert(format!("{target}{}", &path[source.len()..]), data);
                                }
                            }
                            let dirs = fs
                                .dirs
                                .iter()
                                .filter(|path| *path == &source || path.starts_with(&prefix))
                                .cloned()
                                .collect::<Vec<_>>();
                            for path in dirs {
                                fs.dirs.remove(&path);
                                fs.dirs.insert(format!("{target}{}", &path[source.len()..]));
                            }
                            true
                        } else {
                            false
                        }
                    };
                    if renamed {
                        send_reply(&mut stream, 250, "Renamed").await?;
                    } else {
                        send_reply(&mut stream, 550, "Cannot rename entry").await?;
                    }
                }
                "NOOP" => {
                    send_reply(&mut stream, 200, "OK").await?;
                }
                "ABOR" => {
                    send_reply(&mut stream, 226, "Abort successful").await?;
                }
                "QUIT" => {
                    send_reply(&mut stream, 221, "Goodbye").await?;
                    break;
                }
                _ => {
                    send_reply(&mut stream, 502, "Command not implemented").await?;
                }
            }
        }
        clear_data_task(&mut data_task).await;
        Ok(())
    }

    async fn clear_data_task(task: &mut Option<tokio::task::JoinHandle<Option<ServerDataStream>>>) {
        if let Some(task) = task.take() {
            task.abort();
            let _ = task.await;
        }
    }

    fn resolve_mock_path(cwd: &str, argument: &str) -> String {
        if argument.is_empty() {
            return cwd.to_owned();
        }
        let candidate = if argument.starts_with('/') {
            argument.to_owned()
        } else {
            format!("{}/{}", cwd.trim_end_matches('/'), argument)
        };
        normalize_ftp_path(&candidate).unwrap_or(candidate)
    }

    fn parent_path(path: &str) -> String {
        match path.rsplit_once('/') {
            Some(("", _)) | None => "/".to_owned(),
            Some((parent, _)) => parent.to_owned(),
        }
    }

    fn build_mock_listing(state: &Arc<StdMutex<MockFs>>, dir: &str, mlsd: bool) -> String {
        let fs = state.lock().expect("mock fs");
        let mut entries = Vec::new();
        for file in fs.files.keys() {
            if parent_path(file) == dir {
                let name = file.rsplit('/').next().unwrap_or(file);
                let size = fs.files.get(file).map(Vec::len).unwrap_or(0);
                let modified = fs
                    .modified
                    .get(file)
                    .cloned()
                    .unwrap_or_else(|| "20240102030405".to_owned());
                entries.push((name.to_owned(), false, size, modified));
            }
        }
        for child in &fs.dirs {
            if child != dir && parent_path(child) == dir {
                let name = child.rsplit('/').next().unwrap_or(child);
                entries.push((name.to_owned(), true, 0, "20240102030405".to_owned()));
            }
        }
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        let mut output = String::new();
        for (name, is_dir, size, modified) in entries {
            if mlsd {
                if is_dir {
                    output.push_str(&format!("type=dir;modify={modified}; {name}\r\n"));
                } else {
                    output.push_str(&format!(
                        "type=file;size={size};modify={modified}; {name}\r\n"
                    ));
                }
            } else if is_dir {
                output.push_str(&format!(
                    "drwxr-xr-x 2 owner group 0 Jan 02 2024 {name}\r\n"
                ));
            } else {
                output.push_str(&format!(
                    "-rw-r--r-- 1 owner group {size} Jan 02 2024 {name}\r\n"
                ));
            }
        }
        output
    }

    async fn raw_ftp_server(bytes: Vec<u8>) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind raw ftp");
        let address = listener.local_addr().expect("raw ftp addr");
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let _ = socket.write_all(&bytes).await;
                tokio::time::sleep(Duration::from_millis(20)).await;
                let _ = socket.shutdown().await;
            }
        });
        address
    }

    fn test_config(server: &MockFtpServer) -> FtpConfig {
        FtpConfig::new("127.0.0.1", server.address.port(), "user", "secret").with_timeouts(
            Duration::from_secs(2),
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
    }

    #[test]
    fn config_paths_and_debug_are_validated_and_redacted() {
        let config = FtpConfig::new("127.0.0.1", 21, "user-name", "super-secret-password");
        assert_eq!(config.security, FtpSecurity::Plain);
        assert!(config.is_plaintext());
        assert!(config.validate().is_ok());
        let debug = format!("{config:?}");
        assert!(debug.contains("plaintext"));
        assert!(!debug.contains("user-name"));
        assert!(!debug.contains("super-secret-password"));
        let tls = config.clone().with_explicit_tls();
        assert_eq!(tls.security, FtpSecurity::ExplicitTls);
        assert!(!tls.is_plaintext());
        assert!(tls.validate().is_ok());
        assert!(matches!(
            config.clone().with_passive(false).validate(),
            Err(TransportError::FtpUnsupportedMode)
        ));
        assert!(matches!(
            FtpConfig::new("bad host", 21, "user", "pass").validate(),
            Err(TransportError::FtpInvalidConfig(_))
        ));
        assert!(matches!(
            FtpConfig::new("127.0.0.1", 21, "bad\nuser", "pass").validate(),
            Err(TransportError::FtpInvalidConfig(_))
        ));
        assert!(matches!(
            FtpConfig::new("127.0.0.1", 21, "user", "bad\rpass").validate(),
            Err(TransportError::FtpInvalidConfig(_))
        ));
        assert!(matches!(
            config.clone().with_max_transfer_bytes(0).validate(),
            Err(TransportError::FtpInvalidConfig(_))
        ));
        assert!(matches!(
            config
                .clone()
                .with_timeouts(
                    Duration::ZERO,
                    Duration::from_secs(1),
                    Duration::from_secs(1)
                )
                .validate(),
            Err(TransportError::FtpInvalidConfig(_))
        ));

        assert_eq!(
            normalize_ftp_path("/pub//./hello.txt").expect("normalized"),
            "/pub/hello.txt"
        );
        assert_eq!(
            normalize_ftp_path("/pub/../hello.txt").expect("normalized"),
            "/hello.txt"
        );
        assert_eq!(
            normalize_ftp_path("/../../hello.txt").expect("normalized"),
            "/hello.txt"
        );
        assert_eq!(
            normalize_ftp_path("pub/./a/../b").expect("normalized"),
            "pub/b"
        );
        assert_eq!(normalize_ftp_path(".").expect("normalized"), ".");
        assert_eq!(normalize_ftp_path("..").expect("normalized"), "..");
        for invalid in ["", "bad\rpath", "bad\npath", "bad\0path", "bad\tpath"] {
            assert!(matches!(
                normalize_ftp_path(invalid),
                Err(TransportError::FtpInvalidPath)
            ));
        }
        assert!(matches!(
            normalize_ftp_path(&"a".repeat(MAX_FTP_PATH_BYTES + 1)),
            Err(TransportError::FtpInvalidPath)
        ));
    }

    #[tokio::test]
    async fn plain_ftp_login_directory_size_upload_download_and_mutations() {
        let behavior = MockBehavior::default();
        let server = MockFtpServer::start(behavior).await;
        server.seed_dir("/pub");
        server.seed_dir("/pub/sub");
        server.seed_file("/pub/hello.txt", b"hello ftp", "20240102030405");

        let mut client = FtpClient::connect(test_config(&server))
            .await
            .expect("connect ftp");
        assert!(client.is_plaintext());
        assert_eq!(client.security(), FtpSecurity::Plain);
        assert!(client.has_feature("MLSD"));
        assert!(client.has_feature("SIZE"));
        assert_eq!(client.pwd().await.expect("pwd"), "/");
        client.cwd("/pub").await.expect("cwd");
        assert_eq!(client.pwd().await.expect("pwd"), "/pub");
        assert_eq!(client.size("hello.txt").await.expect("size"), 9);
        assert_eq!(
            client.mdtm("hello.txt").await.expect("mdtm"),
            "20240102030405"
        );

        let entries = client.list(None).await.expect("mlsd");
        let file = entries
            .iter()
            .find(|entry| entry.name == "hello.txt")
            .expect("file entry");
        assert_eq!(file.kind, FtpEntryKind::File);
        assert_eq!(file.size, Some(9));
        assert_eq!(file.modified.as_deref(), Some("20240102030405"));
        let directory = entries
            .iter()
            .find(|entry| entry.name == "sub")
            .expect("dir entry");
        assert_eq!(directory.kind, FtpEntryKind::Directory);
        let entries = client.list(Some("/pub")).await.expect("mlsd path");
        assert!(entries.iter().any(|entry| entry.name == "hello.txt"));

        assert_eq!(
            client.download("hello.txt").await.expect("download"),
            b"hello ftp"
        );
        let mut streamed = Vec::new();
        assert_eq!(
            client
                .retr_to("hello.txt", &mut streamed)
                .await
                .expect("retr_to"),
            9
        );
        assert_eq!(streamed, b"hello ftp");

        assert_eq!(
            client
                .upload("upload.bin", b"uploaded-data")
                .await
                .expect("upload"),
            13
        );
        assert_eq!(
            server.file("/pub/upload.bin").as_deref(),
            Some(b"uploaded-data".as_slice())
        );
        assert_eq!(client.size("upload.bin").await.expect("size"), 13);

        client
            .rename("upload.bin", "renamed.bin")
            .await
            .expect("rename");
        assert!(!server.has_file("/pub/upload.bin"));
        assert_eq!(
            client
                .download("renamed.bin")
                .await
                .expect("download renamed"),
            b"uploaded-data"
        );
        assert_eq!(client.mkd("/pub/newdir").await.expect("mkd"), "/pub/newdir");
        assert!(
            client
                .list(Some("/pub"))
                .await
                .expect("list newdir")
                .iter()
                .any(|entry| entry.name == "newdir" && entry.kind == FtpEntryKind::Directory)
        );
        client.rmd("/pub/newdir").await.expect("rmd");
        client.dele("renamed.bin").await.expect("dele");
        assert!(matches!(
            client.size("renamed.bin").await,
            Err(TransportError::FtpServer { code: 550 })
        ));
        client.noop().await.expect("noop");
        client.quit().await.expect("quit");
        assert!(client.is_closed());

        let recorded = server.commands.lock().expect("commands").clone();
        for command in [
            "USER user",
            "PASS",
            "FEAT",
            "TYPE I",
            "MLSD",
            "RETR",
            "STOR",
            "DELE",
        ] {
            assert!(
                recorded.iter().any(|line| line.starts_with(command)) || command == "PASS",
                "missing command {command} in {recorded:?}"
            );
        }
    }

    #[tokio::test]
    async fn ftp_falls_back_to_pasv_and_list() {
        let server = MockFtpServer::start(MockBehavior {
            epsv_unsupported: true,
            mlsd_unsupported: true,
            ..MockBehavior::default()
        })
        .await;
        server.seed_dir("/pub");
        server.seed_file("/pub/file name.txt", b"space-name", "20240102030405");
        let mut client = FtpClient::connect(test_config(&server))
            .await
            .expect("connect fallback");
        assert!(!client.has_feature("MLSD"));
        let entries = client.list(Some("/pub")).await.expect("list fallback");
        let entry = entries
            .iter()
            .find(|entry| entry.name == "file name.txt")
            .expect("listed spaced name");
        assert_eq!(entry.kind, FtpEntryKind::File);
        assert_eq!(entry.size, Some(10));
        assert_eq!(
            client
                .download("/pub/file name.txt")
                .await
                .expect("download"),
            b"space-name"
        );
        let recorded = server.commands.lock().expect("commands").clone();
        assert!(recorded.iter().any(|line| line == "EPSV"));
        assert!(recorded.iter().any(|line| line == "PASV"));
        assert!(recorded.iter().any(|line| line == "MLSD /pub"));
        assert!(recorded.iter().any(|line| line == "LIST /pub"));
    }

    #[tokio::test]
    async fn ftp_maps_authentication_server_errors_and_rejects_injected_paths() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_dir("/pub");
        server.seed_file("/pub/hello.txt", b"hello", "20240102030405");

        let error = FtpClient::connect(
            FtpConfig::new(
                "127.0.0.1",
                server.address.port(),
                "user",
                "wrong-secret-password",
            )
            .with_timeouts(
                Duration::from_secs(2),
                Duration::from_secs(2),
                Duration::from_secs(2),
            ),
        )
        .await
        .expect_err("wrong password must fail");
        assert_eq!(error, TransportError::FtpAuthenticationFailed);
        assert!(!format!("{error} {error:?}").contains("wrong-secret-password"));

        let mut client = FtpClient::connect(test_config(&server))
            .await
            .expect("connect");
        assert_eq!(
            client.size("missing.txt").await.expect_err("missing"),
            TransportError::FtpServer { code: 550 }
        );
        assert_eq!(
            client.cwd("/missing").await.expect_err("missing dir"),
            TransportError::FtpServer { code: 550 }
        );
        let error = client
            .download("hello.txt\r\nDELE /pub/hello.txt")
            .await
            .expect_err("CRLF injection must fail");
        assert_eq!(error, TransportError::FtpInvalidPath);
        assert!(server.has_file("/pub/hello.txt"));
        assert!(
            !server
                .commands
                .lock()
                .expect("commands")
                .iter()
                .any(|line| line == "DELE /pub/hello.txt")
        );
        assert!(!format!("{error} {error:?}").contains("hello.txt\r\n"));
    }

    #[tokio::test]
    async fn ftp_rejects_malicious_control_responses_without_echoing_messages() {
        let oversized = raw_ftp_server(format!("220 {}\r\n", "x".repeat(9_000)).into_bytes()).await;
        let error = FtpClient::connect(FtpConfig::new(
            oversized.ip().to_string(),
            oversized.port(),
            "user",
            "secret",
        ))
        .await
        .expect_err("oversized response");
        assert!(matches!(error, TransportError::FtpProtocol(_)));

        let mut many_lines = String::from("220-Welcome\r\n");
        for _ in 0..70 {
            many_lines.push_str("continuation\r\n");
        }
        many_lines.push_str("220 Done\r\n");
        let address = raw_ftp_server(many_lines.into_bytes()).await;
        let error = FtpClient::connect(FtpConfig::new(
            address.ip().to_string(),
            address.port(),
            "user",
            "secret",
        ))
        .await
        .expect_err("too many response lines");
        assert!(matches!(error, TransportError::FtpProtocol(_)));

        for response in [b"ABC hello\r\n".to_vec(), b"220 hello\n".to_vec()] {
            let address = raw_ftp_server(response).await;
            let error = FtpClient::connect(FtpConfig::new(
                address.ip().to_string(),
                address.port(),
                "user",
                "secret",
            ))
            .await
            .expect_err("malformed response");
            assert!(matches!(error, TransportError::FtpProtocol(_)));
        }

        let address = raw_ftp_server(b"530 super-secret-password rejected\r\n".to_vec()).await;
        let error = FtpClient::connect(FtpConfig::new(
            address.ip().to_string(),
            address.port(),
            "user",
            "super-secret-password",
        ))
        .await
        .expect_err("server rejection");
        assert_eq!(error, TransportError::FtpServer { code: 530 });
        assert!(!format!("{error} {error:?}").contains("super-secret-password"));
    }

    #[tokio::test]
    async fn ftp_enforces_transfer_limits_and_cleans_up_aborted_uploads() {
        let server = MockFtpServer::start(MockBehavior::default()).await;
        server.seed_dir("/pub");
        server.seed_file("/pub/big.bin", &[b'a'; 32], "20240102030405");
        let mut small = FtpClient::connect(test_config(&server).with_max_transfer_bytes(8))
            .await
            .expect("connect small limit");
        assert_eq!(
            small
                .upload("/pub/too-big.bin", b"123456789")
                .await
                .expect_err("upload over limit"),
            TransportError::FtpTransferTooLarge
        );
        assert!(!server.has_file("/pub/too-big.bin"));

        let small_server = MockFtpServer::start(MockBehavior::default()).await;
        small_server.seed_dir("/pub");
        small_server.seed_file("/pub/big.bin", &[b'b'; 32], "20240102030405");
        let mut small = FtpClient::connect(test_config(&small_server).with_max_transfer_bytes(8))
            .await
            .expect("connect small download");
        assert_eq!(
            small
                .download("/pub/big.bin")
                .await
                .expect_err("download over limit"),
            TransportError::FtpTransferTooLarge
        );
        assert!(small_server.has_file("/pub/big.bin"));
        assert!(small.is_closed());
    }

    #[tokio::test]
    async fn ftp_cancellation_aborts_transfers_and_removes_partial_upload() {
        let started = Arc::new(Notify::new());
        let server = MockFtpServer::start(MockBehavior {
            stor_chunk_delay: Duration::from_millis(20),
            stor_started: Some(Arc::clone(&started)),
            ..MockBehavior::default()
        })
        .await;
        server.seed_dir("/pub");
        let cancel = CancellationToken::new();
        let config = test_config(&server).with_cancel(cancel.clone());
        let mut client = FtpClient::connect(config).await.expect("connect");
        let task = tokio::spawn(async move {
            let data = vec![b'z'; 512 * 1024];
            let mut reader = data.as_slice();
            client.stor_from("/pub/cancelled.bin", &mut reader).await
        });
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("upload did not start");
        cancel.cancel();
        let error = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("cancel task timeout")
            .expect("join cancel task")
            .expect_err("cancelled upload must fail");
        assert_eq!(error, TransportError::Cancelled);
        assert!(
            !server.has_file("/pub/cancelled.bin"),
            "partial upload was not removed"
        );

        let retr_started = Arc::new(Notify::new());
        let download_server = MockFtpServer::start(MockBehavior {
            retr_chunk_delay: Duration::from_millis(20),
            retr_started: Some(Arc::clone(&retr_started)),
            ..MockBehavior::default()
        })
        .await;
        let stream_data = vec![b'q'; 512 * 1024];
        download_server.seed_file("/pub/stream.bin", &stream_data, "20240102030405");
        let download_cancel = CancellationToken::new();
        let mut download_client =
            FtpClient::connect(test_config(&download_server).with_cancel(download_cancel.clone()))
                .await
                .expect("connect download");
        let task = tokio::spawn(async move {
            let mut output = Vec::new();
            download_client
                .retr_to("/pub/stream.bin", &mut output)
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), retr_started.notified())
            .await
            .expect("download did not start");
        download_cancel.cancel();
        let error = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("cancel download timeout")
            .expect("join download task")
            .expect_err("cancelled download must fail");
        assert_eq!(error, TransportError::Cancelled);

        let pre_cancelled = CancellationToken::new();
        pre_cancelled.cancel();
        let error = FtpClient::connect(test_config(&server).with_cancel(pre_cancelled))
            .await
            .expect_err("pre-cancelled connect");
        assert_eq!(error, TransportError::Cancelled);
    }

    #[tokio::test]
    async fn explicit_ftps_verifies_roots_hostname_and_transfers_with_tls_data() {
        let server = MockFtpServer::start_tls(MockBehavior::default()).await;
        server.seed_dir("/secure");
        server.seed_file("/secure/hello.txt", b"tls-hello", "20240102030405");
        let untrusted = FtpClient::connect(test_config(&server).with_explicit_tls())
            .await
            .expect_err("self-signed CA must not be trusted by default");
        assert_eq!(untrusted, TransportError::FtpTls);

        let ca = server.tls_cert_der.clone().expect("test CA certificate");
        let mut client = FtpClient::connect(
            test_config(&server)
                .with_explicit_tls()
                .with_extra_root_certificate(ca),
        )
        .await
        .expect("explicit ftps connect");
        assert_eq!(client.security(), FtpSecurity::ExplicitTls);
        assert!(!client.is_plaintext());
        assert!(client.has_feature("AUTH TLS"));
        assert!(server.tls_control.load(Ordering::SeqCst));
        assert_eq!(
            client
                .download("/secure/hello.txt")
                .await
                .expect("ftps download"),
            b"tls-hello"
        );
        assert!(server.tls_data.load(Ordering::SeqCst));
        client
            .upload("/secure/upload.txt", b"encrypted-upload")
            .await
            .expect("ftps upload");
        assert_eq!(
            server.file("/secure/upload.txt").as_deref(),
            Some(b"encrypted-upload".as_slice())
        );
        let entries = client.list(Some("/secure")).await.expect("ftps list");
        assert!(entries.iter().any(|entry| entry.name == "hello.txt"));
        client.quit().await.expect("ftps quit");

        let plain_server = MockFtpServer::start(MockBehavior::default()).await;
        let error = FtpClient::connect(test_config(&plain_server).with_explicit_tls())
            .await
            .expect_err("AUTH TLS on plaintext server must fail");
        assert_eq!(error, TransportError::FtpTlsRequired);
    }
}

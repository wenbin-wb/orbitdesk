use std::fmt;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use russh::client;
use russh::keys::{
    HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key,
};
use russh::{ChannelMsg, ChannelStream, Disconnect};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize;

use crate::connector::{DirectTcpIpConnector, TunnelStream};
use crate::error::TransportError;
use crate::sftp::SftpClient;
use crate::target::{TcpTarget, normalize_host};
use crate::terminal::{SshShellSession, TerminalSize};

const MAX_USER_LENGTH: usize = 128;

#[derive(Clone)]
pub struct SecretText(String);

impl SecretText {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl Drop for SecretText {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone)]
pub enum SshAuth {
    Password(SecretText),
    PrivateKey {
        pem: SecretText,
        passphrase: Option<SecretText>,
    },
}

impl SshAuth {
    pub fn password(value: impl Into<String>) -> Self {
        Self::Password(SecretText::new(value))
    }

    pub fn private_key(pem: impl Into<String>, passphrase: Option<String>) -> Self {
        Self::PrivateKey {
            pem: SecretText::new(pem),
            passphrase: passphrase.map(SecretText::new),
        }
    }
}

impl fmt::Debug for SshAuth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => formatter.write_str("Password([REDACTED])"),
            Self::PrivateKey { passphrase, .. } => formatter
                .debug_struct("PrivateKey")
                .field("pem", &"[REDACTED]")
                .field("passphrase", &passphrase.as_ref().map(|_| "[REDACTED]"))
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshEndpoint {
    host: String,
    port: u16,
    user: String,
}

impl SshEndpoint {
    pub fn new(host: &str, port: u16, user: &str) -> Result<Self, TransportError> {
        if port == 0 {
            return Err(TransportError::InvalidEndpoint);
        }
        let host = normalize_host(host).map_err(|_| TransportError::InvalidEndpoint)?;
        let user = user.trim();
        if user.is_empty()
            || user.len() > MAX_USER_LENGTH
            || !user.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'+' | b'-')
            })
        {
            return Err(TransportError::InvalidEndpoint);
        }
        Ok(Self {
            host,
            port,
            user: user.to_owned(),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub const fn port(&self) -> u16 {
        self.port
    }

    pub fn user(&self) -> &str {
        &self.user
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyPolicy {
    PinnedSha256(String),
}

impl HostKeyPolicy {
    pub fn pinned_sha256(fingerprint: impl Into<String>) -> Result<Self, TransportError> {
        let fingerprint = fingerprint.into();
        let trimmed = fingerprint.trim();
        let encoded = trimmed
            .strip_prefix("SHA256:")
            .ok_or(TransportError::InvalidHostKeyFingerprint)?;
        if encoded.len() != 43
            || !encoded.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'-' | b'_')
            })
        {
            return Err(TransportError::InvalidHostKeyFingerprint);
        }
        Ok(Self::PinnedSha256(trimmed.to_owned()))
    }

    fn accepts(&self, presented: &PublicKeyOrCertificate) -> bool {
        match self {
            Self::PinnedSha256(expected) => {
                let actual = presented
                    .public_key()
                    .fingerprint(HashAlg::Sha256)
                    .to_string();
                actual == *expected
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SshTimeouts {
    pub connect: Duration,
    pub handshake: Duration,
    pub channel_open: Duration,
    pub keepalive_interval: Option<Duration>,
    pub keepalive_max: usize,
}

impl Default for SshTimeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            handshake: Duration::from_secs(20),
            channel_open: Duration::from_secs(15),
            keepalive_interval: Some(Duration::from_secs(30)),
            keepalive_max: 3,
        }
    }
}

#[derive(Clone)]
pub struct SshConfig {
    pub endpoint: SshEndpoint,
    pub auth: SshAuth,
    pub host_key: HostKeyPolicy,
    pub timeouts: SshTimeouts,
}

impl fmt::Debug for SshConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SshConfig")
            .field("endpoint", &self.endpoint)
            .field("auth", &self.auth)
            .field("host_key", &self.host_key)
            .field("timeouts", &self.timeouts)
            .finish()
    }
}

impl SshConfig {
    pub fn new(
        endpoint: SshEndpoint,
        auth: SshAuth,
        host_key: HostKeyPolicy,
    ) -> Result<Self, TransportError> {
        validate_auth(&auth)?;
        if matches!(host_key, HostKeyPolicy::PinnedSha256(ref value) if value.is_empty()) {
            return Err(TransportError::InvalidHostKeyFingerprint);
        }
        Ok(Self {
            endpoint,
            auth,
            host_key,
            timeouts: SshTimeouts::default(),
        })
    }

    pub fn with_timeouts(mut self, timeouts: SshTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }
}

fn validate_auth(auth: &SshAuth) -> Result<(), TransportError> {
    match auth {
        SshAuth::Password(password) if password.is_empty() => {
            Err(TransportError::InvalidCredentials)
        }
        SshAuth::Password(_) => Ok(()),
        SshAuth::PrivateKey { pem, .. } if pem.is_empty() => {
            Err(TransportError::InvalidCredentials)
        }
        SshAuth::PrivateKey { .. } => Ok(()),
    }
}

enum PreparedAuth {
    Password,
    PrivateKey(Arc<PrivateKey>),
}

struct PinnedHostKeyHandler {
    policy: HostKeyPolicy,
}

impl client::Handler for PinnedHostKeyHandler {
    type Error = TransportError;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if self.policy.accepts(server_public_key) {
            Ok(true)
        } else {
            let actual = server_public_key
                .public_key()
                .fingerprint(HashAlg::Sha256)
                .to_string();
            let expected = match &self.policy {
                HostKeyPolicy::PinnedSha256(value) => value.clone(),
            };
            Err(TransportError::HostKeyMismatch { expected, actual })
        }
    }
}

pub struct SshConnection {
    handle: Arc<Mutex<client::Handle<PinnedHostKeyHandler>>>,
    fingerprint: String,
    channel_open_timeout: Duration,
    closed: AtomicBool,
}

/// Keeps the underlying SSH connection alive for subsystems (SFTP) that
/// outlive the call that opened them.
pub(crate) struct ConnectionGuard {
    _handle: Arc<Mutex<client::Handle<PinnedHostKeyHandler>>>,
}

impl ConnectionGuard {
    fn new(handle: Arc<Mutex<client::Handle<PinnedHostKeyHandler>>>) -> Self {
        Self { _handle: handle }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub exit_status: Option<u32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl fmt::Debug for SshConnection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SshConnection")
            .field("fingerprint", &self.fingerprint)
            .field("closed", &self.closed.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl SshConnection {
    pub async fn connect(
        config: &SshConfig,
        cancel: CancellationToken,
    ) -> Result<Self, TransportError> {
        validate_auth(&config.auth)?;
        let prepared = match &config.auth {
            SshAuth::Password(_) => PreparedAuth::Password,
            SshAuth::PrivateKey { pem, passphrase } => {
                let key =
                    decode_secret_key(pem.expose(), passphrase.as_ref().map(SecretText::expose))
                        .map_err(|_| TransportError::InvalidCredentials)?;
                PreparedAuth::PrivateKey(Arc::new(key))
            }
        };
        let HostKeyPolicy::PinnedSha256(expected_fingerprint) = &config.host_key;
        let expected_fingerprint = expected_fingerprint.clone();

        let socket = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                config.timeouts.connect,
                TcpStream::connect((config.endpoint.host(), config.endpoint.port())),
            ) => match result {
                Ok(Ok(socket)) => socket,
                Ok(Err(error)) => return Err(TransportError::from(error)),
                Err(_) => return Err(TransportError::ConnectTimeout),
            }
        };
        socket.set_nodelay(true)?;

        let mut ssh_config = client::Config::default();
        ssh_config.nodelay = true;
        ssh_config.keepalive_interval = config.timeouts.keepalive_interval;
        ssh_config.keepalive_max = config.timeouts.keepalive_max;
        ssh_config.inactivity_timeout = None;
        let ssh_config = Arc::new(ssh_config);
        let handler = PinnedHostKeyHandler {
            policy: HostKeyPolicy::PinnedSha256(expected_fingerprint.clone()),
        };
        let mut handle = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                config.timeouts.handshake,
                client::connect_stream(ssh_config, socket, handler),
            ) => match result {
                Ok(Ok(handle)) => handle,
                Ok(Err(error)) => return Err(error),
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        };

        let user = config.endpoint.user();
        let authenticated = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(config.timeouts.handshake, async {
                match (&config.auth, prepared) {
                    (SshAuth::Password(password), PreparedAuth::Password) => {
                        let result = handle
                            .authenticate_password(user, password.expose())
                            .await
                            .map_err(TransportError::from)?;
                        if result.success() {
                            Ok(())
                        } else {
                            Err(TransportError::AuthenticationFailed)
                        }
                    }
                    (SshAuth::PrivateKey { .. }, PreparedAuth::PrivateKey(key)) => {
                        let hash = handle
                            .best_supported_rsa_hash()
                            .await
                            .map_err(TransportError::from)?
                            .flatten();
                        let result = handle
                            .authenticate_publickey(
                                user,
                                PrivateKeyWithHashAlg::new(Arc::clone(&key), hash),
                            )
                            .await
                            .map_err(TransportError::from)?;
                        if result.success() {
                            Ok(())
                        } else {
                            Err(TransportError::AuthenticationFailed)
                        }
                    }
                    _ => Err(TransportError::InvalidCredentials),
                }
            }) => match result {
                Ok(Ok(())) => true,
                Ok(Err(error)) => return Err(error),
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        };
        if !authenticated {
            return Err(TransportError::AuthenticationFailed);
        }

        Ok(Self {
            handle: Arc::new(Mutex::new(handle)),
            fingerprint: expected_fingerprint,
            channel_open_timeout: config.timeouts.channel_open,
            closed: AtomicBool::new(false),
        })
    }

    pub fn pinned_fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub async fn open_shell(
        &self,
        size: TerminalSize,
        cancel: CancellationToken,
    ) -> Result<SshShellSession, TransportError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(TransportError::Closed);
        }
        let handle = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            handle = self.handle.lock() => handle,
        };
        let mut channel = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                self.channel_open_timeout,
                handle.channel_open_session(),
            ) => match result {
                Ok(Ok(channel)) => channel,
                Ok(Err(error)) => {
                    return Err(TransportError::ChannelOpenFailed(error.to_string()));
                }
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                self.channel_open_timeout,
                channel.request_pty(
                    true,
                    "xterm-256color",
                    u32::from(size.cols),
                    u32::from(size.rows),
                    0,
                    0,
                    &[],
                ),
            ) => match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    return Err(TransportError::ChannelOpenFailed(error.to_string()));
                }
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        };
        await_channel_request(&mut channel, self.channel_open_timeout, &cancel).await?;
        tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                self.channel_open_timeout,
                channel.request_shell(true),
            ) => match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    return Err(TransportError::ChannelOpenFailed(error.to_string()));
                }
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        };
        await_channel_request(&mut channel, self.channel_open_timeout, &cancel).await?;
        drop(handle);
        let (reader, writer) = channel.split();
        Ok(SshShellSession::start(reader, Arc::new(writer), cancel))
    }

    pub async fn open_sftp(&self, cancel: CancellationToken) -> Result<SftpClient, TransportError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(TransportError::Closed);
        }
        let channel = {
            let handle = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                handle = self.handle.lock() => handle,
            };
            tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(self.channel_open_timeout, handle.channel_open_session()) => match result {
                    Ok(Ok(channel)) => channel,
                    Ok(Err(error)) => {
                        return Err(TransportError::ChannelOpenFailed(error.to_string()));
                    }
                    Err(_) => return Err(TransportError::HandshakeTimeout),
                }
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                self.channel_open_timeout,
                channel.request_subsystem(true, "sftp"),
            ) => match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    return Err(TransportError::ChannelOpenFailed(error.to_string()));
                }
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        }
        let stream = channel.into_stream();
        let session = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                self.channel_open_timeout,
                russh_sftp::client::SftpSession::new(stream),
            ) => match result {
                Ok(Ok(session)) => session,
                Ok(Err(error)) => {
                    return Err(TransportError::Ssh(format!("SFTP 初始化失败: {error}")));
                }
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        };
        Ok(SftpClient::new(
            session,
            ConnectionGuard::new(Arc::clone(&self.handle)),
        ))
    }

    pub async fn run_command(
        &self,
        command: &str,
        cancel: CancellationToken,
        max_output_bytes: usize,
    ) -> Result<CommandOutput, TransportError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(TransportError::Closed);
        }
        let mut channel = {
            let handle = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                handle = self.handle.lock() => handle,
            };
            let channel = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(self.channel_open_timeout, handle.channel_open_session()) => match result {
                    Ok(Ok(channel)) => channel,
                    Ok(Err(error)) => {
                        return Err(TransportError::ChannelOpenFailed(error.to_string()));
                    }
                    Err(_) => return Err(TransportError::HandshakeTimeout),
                }
            };
            tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(self.channel_open_timeout, channel.exec(true, command)) => match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        return Err(TransportError::ChannelOpenFailed(error.to_string()));
                    }
                    Err(_) => return Err(TransportError::HandshakeTimeout),
                }
            }
            channel
        };

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut exit_status = None;
        loop {
            let message = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                message = channel.wait() => message,
            };
            match message {
                Some(russh::ChannelMsg::Data { data }) => {
                    append_bounded(&mut stdout, &data, max_output_bytes);
                }
                Some(russh::ChannelMsg::ExtendedData { data, .. }) => {
                    append_bounded(&mut stderr, &data, max_output_bytes);
                }
                Some(russh::ChannelMsg::ExitStatus {
                    exit_status: status,
                }) => {
                    exit_status = Some(status);
                }
                Some(russh::ChannelMsg::Eof | russh::ChannelMsg::Close) | None => break,
                Some(_) => {}
            }
        }
        Ok(CommandOutput {
            exit_status,
            stdout,
            stderr,
        })
    }
}

async fn await_channel_request(
    channel: &mut russh::Channel<client::Msg>,
    request_timeout: Duration,
    cancel: &CancellationToken,
) -> Result<(), TransportError> {
    loop {
        let message = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(request_timeout, channel.wait()) => match result {
                Ok(message) => message,
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        };
        match message {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Failure) => {
                return Err(TransportError::ChannelOpenFailed(
                    "SSH 服务端拒绝了通道请求".to_string(),
                ));
            }
            Some(ChannelMsg::Close) | None => return Err(TransportError::Closed),
            Some(_) => {}
        }
    }
}

fn append_bounded(target: &mut Vec<u8>, data: &[u8], max_output_bytes: usize) {
    let remaining = max_output_bytes.saturating_sub(target.len());
    if remaining > 0 {
        target.extend_from_slice(&data[..data.len().min(remaining)]);
    }
}

#[async_trait]
impl DirectTcpIpConnector for SshConnection {
    async fn open_tcpip(
        &self,
        target: &TcpTarget,
        cancel: CancellationToken,
    ) -> Result<Box<dyn TunnelStream>, TransportError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(TransportError::Closed);
        }
        let handle = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            handle = self.handle.lock() => handle,
        };
        let channel = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                self.channel_open_timeout,
                handle.channel_open_direct_tcpip(
                    target.host(),
                    u32::from(target.port()),
                    "127.0.0.1",
                    0,
                ),
            ) => match result {
                Ok(Ok(channel)) => channel,
                Ok(Err(error)) => {
                    return Err(TransportError::ChannelOpenFailed(error.to_string()));
                }
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        };
        drop(handle);
        let stream: ChannelStream<client::Msg> = channel.into_stream();
        Ok(Box::new(stream))
    }

    async fn is_closed(&self) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return true;
        }
        let handle = self.handle.lock().await;
        handle.is_closed()
    }

    async fn close(&self) -> Result<(), TransportError> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let handle = self.handle.lock().await;
        match handle.disconnect(Disconnect::ByApplication, "", "en").await {
            Ok(()) | Err(russh::Error::SendError) | Err(russh::Error::Disconnect) => Ok(()),
            Err(error) => Err(TransportError::from(error)),
        }
    }
}

#[async_trait]
pub trait SshConnectorFactory: Send + Sync {
    async fn connect(
        &self,
        machine_id: &str,
        cancel: CancellationToken,
    ) -> Result<Arc<dyn DirectTcpIpConnector>, TransportError>;
}

pub struct FixedSshConnectorFactory {
    machine_id: String,
    config: Arc<SshConfig>,
}

impl FixedSshConnectorFactory {
    pub fn new(machine_id: impl Into<String>, config: SshConfig) -> Self {
        Self {
            machine_id: machine_id.into(),
            config: Arc::new(config),
        }
    }
}

#[async_trait]
impl SshConnectorFactory for FixedSshConnectorFactory {
    async fn connect(
        &self,
        machine_id: &str,
        cancel: CancellationToken,
    ) -> Result<Arc<dyn DirectTcpIpConnector>, TransportError> {
        if machine_id != self.machine_id {
            return Err(TransportError::UnknownMachine(machine_id.to_owned()));
        }
        let connection = SshConnection::connect(&self.config, cancel).await?;
        Ok(Arc::new(connection))
    }
}

pub fn host_key_fingerprint(key: &russh::keys::PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyProbe {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    pub public_key: String,
}

struct CaptureHostKeyHandler {
    captured: Arc<StdMutex<Option<russh::keys::PublicKey>>>,
}

impl client::Handler for CaptureHostKeyHandler {
    type Error = TransportError;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let public_key = server_public_key.public_key().clone();
        *self
            .captured
            .lock()
            .map_err(|_| TransportError::Ssh("主机密钥探测锁不可用".to_owned()))? =
            Some(public_key);
        Ok(false)
    }
}

pub async fn probe_host_key(
    host: &str,
    port: u16,
    cancel: CancellationToken,
    timeouts: SshTimeouts,
) -> Result<HostKeyProbe, TransportError> {
    let endpoint = SshEndpoint::new(host, port, "orbitdesk-probe")?;
    let socket = tokio::select! {
        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
        result = timeout(
            timeouts.connect,
            TcpStream::connect((endpoint.host(), endpoint.port())),
        ) => match result {
            Ok(Ok(socket)) => socket,
            Ok(Err(error)) => return Err(TransportError::from(error)),
            Err(_) => return Err(TransportError::ConnectTimeout),
        }
    };
    socket.set_nodelay(true)?;
    let captured = Arc::new(StdMutex::new(None));
    let handler = CaptureHostKeyHandler {
        captured: Arc::clone(&captured),
    };
    let config = Arc::new(client::Config::default());
    tokio::select! {
        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
        result = timeout(
            timeouts.handshake,
            client::connect_stream(config, socket, handler),
        ) => match result {
            Ok(_) => {}
            Err(_) => return Err(TransportError::HandshakeTimeout),
        }
    };
    let public_key = captured
        .lock()
        .map_err(|_| TransportError::Ssh("主机密钥探测锁不可用".to_owned()))?
        .take()
        .ok_or_else(|| TransportError::Ssh("服务器未提供 SSH 主机密钥".to_owned()))?;
    let encoded = public_key
        .to_openssh()
        .map_err(|error| TransportError::Ssh(error.to_string()))?;
    let fields = encoded.split_whitespace().collect::<Vec<_>>();
    if fields.len() < 2 {
        return Err(TransportError::Ssh("无法编码 SSH 主机公钥".to_owned()));
    }
    Ok(HostKeyProbe {
        host: endpoint.host().to_owned(),
        port: endpoint.port(),
        algorithm: fields[0].to_owned(),
        fingerprint: host_key_fingerprint(&public_key),
        public_key: format!("{} {}", fields[0], fields[1]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;

    #[test]
    fn endpoints_and_host_key_pins_are_validated() {
        let endpoint = SshEndpoint::new("192.0.2.10", 22, "ops").unwrap();
        assert_eq!(endpoint.host(), "192.0.2.10");
        assert_eq!(endpoint.user(), "ops");
        let ipv6 = SshEndpoint::new("[2001:db8::1]", 2222, "deploy").unwrap();
        assert_eq!(ipv6.host(), "2001:db8::1");

        for (host, port, user) in [
            ("", 22, "ops"),
            ("host name", 22, "ops"),
            ("host", 0, "ops"),
            ("host", 22, ""),
            ("host", 22, "ops;id"),
        ] {
            assert_eq!(
                SshEndpoint::new(host, port, user).unwrap_err(),
                TransportError::InvalidEndpoint
            );
        }

        let valid = format!("SHA256:{}", "A".repeat(43));
        assert!(HostKeyPolicy::pinned_sha256(&valid).is_ok());
        for invalid in ["", "md5:abc", "SHA256:bad value", "SHA256:short"] {
            assert_eq!(
                HostKeyPolicy::pinned_sha256(invalid).unwrap_err(),
                TransportError::InvalidHostKeyFingerprint
            );
        }
    }

    #[test]
    fn secrets_are_redacted_from_debug_output() {
        let auth = SshAuth::private_key("PRIVATE-KEY-CONTENT", Some("PASSPHRASE".into()));
        let config = SshConfig::new(
            SshEndpoint::new("host", 22, "root").unwrap(),
            auth,
            HostKeyPolicy::pinned_sha256(format!("SHA256:{}", "A".repeat(43))).unwrap(),
        )
        .unwrap();
        let debug = format!("{config:?}");
        assert!(!debug.contains("PRIVATE-KEY-CONTENT"));
        assert!(!debug.contains("PASSPHRASE"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn numeric_hosts_are_canonicalized_for_connect() {
        assert_eq!(
            SshEndpoint::new("2001:0db8::1", 22, "root").unwrap().host(),
            "2001:db8::1"
        );
        assert_eq!(
            SshEndpoint::new("192.0.2.1", 22, "root").unwrap().host(),
            "192.0.2.1"
        );
        assert!(SshEndpoint::new("127.0.0.1", 22, "root").is_ok());
        assert_eq!(
            SshEndpoint::new("::ffff:192.0.2.1", 22, "root")
                .unwrap()
                .host()
                .parse::<IpAddr>()
                .unwrap(),
            "::ffff:192.0.2.1".parse::<IpAddr>().unwrap()
        );
    }
}

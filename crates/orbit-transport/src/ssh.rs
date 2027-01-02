use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use russh::client;
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::AgentSessionBinding;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{
    Certificate, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyBase64,
    PublicKeyOrCertificate, decode_secret_key, parse_public_key_base64,
};
use russh::{AgentAuthError, ChannelMsg, ChannelOpenFailure, ChannelStream, Disconnect};
use tokio::io::copy_bidirectional;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize;

use crate::connector::{DirectTcpIpConnector, TunnelStream};
use crate::error::TransportError;
use crate::outbound::{SshOutboundProxy, connect_outbound_proxy};
use crate::sftp::SftpClient;
use crate::target::{TcpTarget, normalize_host};
use crate::terminal::{SshShellSession, TerminalSize};

const MAX_USER_LENGTH: usize = 128;
pub const MAX_PROXY_JUMP_HOPS: usize = 5;
pub const MAX_KEYBOARD_INTERACTIVE_ROUNDS: usize = 8;
pub const MAX_KEYBOARD_INTERACTIVE_PROMPTS: usize = 16;
pub const MAX_KEYBOARD_INTERACTIVE_PROMPT_BYTES: usize = 4_096;
pub const MAX_KEYBOARD_INTERACTIVE_ANSWER_BYTES: usize = 4_096;
pub const MAX_KEYBOARD_INTERACTIVE_TOTAL_ANSWER_BYTES: usize = 64 * 1024;
const MAX_KEYBOARD_INTERACTIVE_NAME_BYTES: usize = 128;
const MAX_KEY_CERTIFICATE_BYTES: usize = 64 * 1024;
pub const MAX_REMOTE_FORWARDS: usize = 16;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardInteractivePrompt {
    pub prompt: String,
    pub echo: bool,
}

#[async_trait]
pub trait KeyboardInteractiveResponder: Send + Sync {
    async fn respond(
        &self,
        prompts: &[KeyboardInteractivePrompt],
    ) -> Result<Vec<String>, TransportError>;
}

#[derive(Clone)]
pub enum SshAuth {
    Password(SecretText),
    PrivateKey {
        pem: SecretText,
        passphrase: Option<SecretText>,
    },
    PrivateKeyCertificate {
        pem: SecretText,
        passphrase: Option<SecretText>,
        certificate: SecretText,
    },
    Agent,
    KeyboardInteractive {
        name: String,
        responder: Arc<dyn KeyboardInteractiveResponder>,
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

    pub fn private_key_certificate(
        pem: impl Into<String>,
        passphrase: Option<String>,
        certificate: impl Into<String>,
    ) -> Self {
        Self::PrivateKeyCertificate {
            pem: SecretText::new(pem),
            passphrase: passphrase.map(SecretText::new),
            certificate: SecretText::new(certificate),
        }
    }

    pub const fn agent() -> Self {
        Self::Agent
    }

    pub fn keyboard_interactive(
        name: impl Into<String>,
        responder: Arc<dyn KeyboardInteractiveResponder>,
    ) -> Self {
        Self::KeyboardInteractive {
            name: name.into(),
            responder,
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
            Self::PrivateKeyCertificate { passphrase, .. } => formatter
                .debug_struct("PrivateKeyCertificate")
                .field("pem", &"[REDACTED]")
                .field("certificate", &"[REDACTED]")
                .field("passphrase", &passphrase.as_ref().map(|_| "[REDACTED]"))
                .finish(),
            Self::Agent => formatter.write_str("Agent"),
            Self::KeyboardInteractive { name, .. } => formatter
                .debug_struct("KeyboardInteractive")
                .field("name", name)
                .field("responder", &"[RESPONDER]")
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
    pub identities_only: bool,
    agent_identity: Option<SecretText>,
    agent_socket: Option<PathBuf>,
    outbound_proxy: Option<SshOutboundProxy>,
    forward_agent: bool,
    jump: Option<Box<SshConfig>>,
}

impl fmt::Debug for SshConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SshConfig")
            .field("endpoint", &self.endpoint)
            .field("auth", &self.auth)
            .field("host_key", &self.host_key)
            .field("timeouts", &self.timeouts)
            .field("identities_only", &self.identities_only)
            .field(
                "agent_identity",
                &self.agent_identity.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "agent_socket",
                &self.agent_socket.as_ref().map(|_| "[REDACTED]"),
            )
            .field("outbound_proxy", &self.outbound_proxy)
            .field("forward_agent", &self.forward_agent)
            .field("jump", &self.jump)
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
            identities_only: false,
            agent_identity: None,
            agent_socket: None,
            outbound_proxy: None,
            forward_agent: false,
            jump: None,
        })
    }

    pub fn with_timeouts(mut self, timeouts: SshTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    /// Restrict agent authentication to explicitly configured identities.
    ///
    /// When `identities_only` is true and [`Self::with_agent_identity`] is set,
    /// only that identity is offered to the server. When no identity is set,
    /// all identities loaded in the agent are eligible.
    pub fn with_identities_only(mut self, identities_only: bool) -> Self {
        self.identities_only = identities_only;
        self
    }

    /// Prefer or restrict agent authentication to a public key.
    ///
    /// Accepts an OpenSSH public key line, a bare base64 public key blob, or a
    /// `SHA256:...` fingerprint. With `identities_only` false the matching
    /// identity is tried first, then remaining agent identities.
    pub fn with_agent_identity(mut self, identity: impl Into<String>) -> Self {
        self.agent_identity = Some(SecretText::new(identity));
        self
    }

    /// Override the agent socket/named pipe path. By default the agent is
    /// discovered via `SSH_AUTH_SOCK` (Unix) or OpenSSH named pipe/Pageant
    /// (Windows).
    pub fn with_agent_socket(mut self, socket: impl Into<PathBuf>) -> Self {
        self.agent_socket = Some(socket.into());
        self
    }

    pub fn with_outbound_proxy(mut self, proxy: SshOutboundProxy) -> Self {
        self.outbound_proxy = Some(proxy);
        self
    }

    pub fn outbound_proxy(&self) -> Option<&SshOutboundProxy> {
        self.outbound_proxy.as_ref()
    }

    pub fn with_agent_forwarding(mut self, forward_agent: bool) -> Self {
        self.forward_agent = forward_agent;
        self
    }

    pub const fn agent_forwarding(&self) -> bool {
        self.forward_agent
    }

    /// Connects to this endpoint through `jump`. Jump configs are recursive:
    /// `target.via(inner.via(outer))` connects to `outer`, opens a direct-tcpip
    /// channel to `inner`, then opens the final channel to `target`.
    pub fn via(mut self, jump: SshConfig) -> Self {
        self.jump = Some(Box::new(jump));
        self
    }

    pub fn jump(&self) -> Option<&SshConfig> {
        self.jump.as_deref()
    }

    pub fn jump_depth(&self) -> usize {
        let mut depth = 0usize;
        let mut current = self.jump.as_deref();
        while let Some(config) = current {
            depth += 1;
            current = config.jump.as_deref();
        }
        depth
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
        SshAuth::PrivateKeyCertificate {
            pem, certificate, ..
        } => {
            if pem.is_empty()
                || certificate.is_empty()
                || certificate.expose().len() > MAX_KEY_CERTIFICATE_BYTES
                || certificate.expose().contains('\0')
            {
                return Err(TransportError::InvalidCredentials);
            }
            Ok(())
        }
        SshAuth::Agent => Ok(()),
        SshAuth::KeyboardInteractive { name, .. }
            if name.len() > MAX_KEYBOARD_INTERACTIVE_NAME_BYTES
                || name.chars().any(char::is_control) =>
        {
            Err(TransportError::InvalidCredentials)
        }
        SshAuth::KeyboardInteractive { .. } => Ok(()),
    }
}

enum PreparedAuth {
    Password,
    PrivateKey(Arc<PrivateKey>),
    PrivateKeyCertificate {
        key: Arc<PrivateKey>,
        certificate: Box<Certificate>,
    },
    Agent,
    KeyboardInteractive,
}

fn prepare_auth(auth: &SshAuth) -> Result<PreparedAuth, TransportError> {
    validate_auth(auth)?;
    match auth {
        SshAuth::Password(_) => Ok(PreparedAuth::Password),
        SshAuth::PrivateKey { pem, passphrase } => {
            let key = decode_secret_key(pem.expose(), passphrase.as_ref().map(SecretText::expose))
                .map_err(|_| TransportError::InvalidCredentials)?;
            Ok(PreparedAuth::PrivateKey(Arc::new(key)))
        }
        SshAuth::PrivateKeyCertificate {
            pem,
            passphrase,
            certificate,
        } => {
            let key = decode_secret_key(pem.expose(), passphrase.as_ref().map(SecretText::expose))
                .map_err(|_| TransportError::InvalidCredentials)?;
            let certificate = Certificate::from_openssh(certificate.expose())
                .map_err(|_| TransportError::InvalidCredentials)?;
            if certificate.public_key() != key.public_key().key_data() {
                return Err(TransportError::InvalidCredentials);
            }
            Ok(PreparedAuth::PrivateKeyCertificate {
                key: Arc::new(key),
                certificate: Box::new(certificate),
            })
        }
        SshAuth::Agent => Ok(PreparedAuth::Agent),
        SshAuth::KeyboardInteractive { .. } => Ok(PreparedAuth::KeyboardInteractive),
    }
}

type DynamicAgentClient = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

#[cfg(unix)]
async fn connect_agent_client(socket: Option<&Path>) -> Result<DynamicAgentClient, TransportError> {
    let client = match socket {
        Some(path) => AgentClient::connect_uds(path)
            .await
            .map_err(map_agent_transport_error)?,
        None => AgentClient::connect_env()
            .await
            .map_err(map_agent_transport_error)?,
    };
    Ok(client.dynamic())
}

#[cfg(windows)]
async fn connect_agent_client(socket: Option<&Path>) -> Result<DynamicAgentClient, TransportError> {
    if let Some(path) = socket {
        let client = AgentClient::connect_named_pipe(path.to_path_buf())
            .await
            .map_err(map_agent_transport_error)?;
        return Ok(client.dynamic());
    }
    if let Ok(path) = std::env::var("SSH_AUTH_SOCK")
        && let Ok(client) = AgentClient::connect_named_pipe(std::ffi::OsString::from(path)).await
    {
        return Ok(client.dynamic());
    }
    if let Ok(client) = AgentClient::connect_pageant().await {
        return Ok(client.dynamic());
    }
    Err(TransportError::SshAgentUnavailable)
}

#[cfg(not(any(unix, windows)))]
async fn connect_agent_client(
    _socket: Option<&Path>,
) -> Result<DynamicAgentClient, TransportError> {
    Err(TransportError::SshAgentUnsupported)
}

fn map_agent_transport_error(error: russh::keys::Error) -> TransportError {
    match error {
        russh::keys::Error::AgentProtocolError
        | russh::keys::Error::SshKey(_)
        | russh::keys::Error::SshEncoding(_)
        | russh::keys::Error::Decode(_) => TransportError::SshAgentProtocol,
        _ => TransportError::SshAgentUnavailable,
    }
}

fn map_agent_key_error(error: russh::keys::Error) -> Option<TransportError> {
    match error {
        russh::keys::Error::AgentFailure => None,
        other => Some(map_agent_transport_error(other)),
    }
}

enum AgentIdentityFilter {
    Fingerprint(String),
    PublicKey(String),
}

fn parse_agent_identity_filter(raw: &str) -> Result<AgentIdentityFilter, TransportError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(TransportError::InvalidCredentials);
    }
    if let Some(encoded) = trimmed.strip_prefix("SHA256:") {
        if encoded.len() == 43
            && encoded.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'-' | b'_')
            })
        {
            return Ok(AgentIdentityFilter::Fingerprint(trimmed.to_owned()));
        }
        return Err(TransportError::InvalidCredentials);
    }
    let mut tokens = trimmed.split_whitespace();
    if let Some(first) = tokens.next()
        && let Ok(key) = parse_public_key_base64(first)
    {
        return Ok(AgentIdentityFilter::PublicKey(key.public_key_base64()));
    }
    if let Some(second) = tokens.next()
        && let Ok(key) = parse_public_key_base64(second)
    {
        return Ok(AgentIdentityFilter::PublicKey(key.public_key_base64()));
    }
    Err(TransportError::InvalidCredentials)
}

fn identity_matches_filter(identity: &AgentIdentity, filter: &AgentIdentityFilter) -> bool {
    let public_key = identity.public_key();
    match filter {
        AgentIdentityFilter::Fingerprint(expected) => {
            public_key.fingerprint(HashAlg::Sha256).to_string() == *expected
        }
        AgentIdentityFilter::PublicKey(expected) => public_key.public_key_base64() == *expected,
    }
}

fn select_agent_identities(
    identities: Vec<AgentIdentity>,
    config: &SshConfig,
) -> Result<Vec<AgentIdentity>, TransportError> {
    if identities.is_empty() {
        return Err(TransportError::SshAgentNoIdentities);
    }
    let Some(identity_filter) = config.agent_identity.as_ref() else {
        return Ok(identities);
    };
    let filter = parse_agent_identity_filter(identity_filter.expose())?;
    let mut matching = Vec::new();
    let mut remaining = Vec::new();
    for identity in identities {
        if identity_matches_filter(&identity, &filter) {
            matching.push(identity);
        } else {
            remaining.push(identity);
        }
    }
    if matching.is_empty() {
        return Err(TransportError::SshAgentIdentityNotFound);
    }
    if config.identities_only {
        Ok(matching)
    } else {
        matching.extend(remaining);
        Ok(matching)
    }
}

async fn authenticate_agent(
    handle: &mut client::Handle<PinnedHostKeyHandler>,
    user: &str,
    config: &SshConfig,
) -> Result<(), TransportError> {
    let mut agent = connect_agent_client(config.agent_socket.as_deref()).await?;
    let identities = agent
        .request_identities()
        .await
        .map_err(map_agent_transport_error)?;
    let identities = select_agent_identities(identities, config)?;
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(TransportError::from)?
        .flatten();
    for identity in identities {
        let result = match &identity {
            AgentIdentity::PublicKey { key, .. } => {
                handle
                    .authenticate_publickey_with(user, key.clone(), hash, &mut agent)
                    .await
            }
            AgentIdentity::Certificate { certificate, .. } => {
                handle
                    .authenticate_certificate_with(user, certificate.clone(), hash, &mut agent)
                    .await
            }
        };
        match result {
            Ok(auth_result) if auth_result.success() => return Ok(()),
            Ok(_) => {}
            Err(AgentAuthError::Send(_)) => {
                return Err(TransportError::Ssh("SSH 认证消息发送失败".to_owned()));
            }
            Err(AgentAuthError::Key(error)) => {
                if let Some(mapped) = map_agent_key_error(error) {
                    return Err(mapped);
                }
            }
        }
    }
    Err(TransportError::AuthenticationFailed)
}

struct KeyboardInteractiveAnswers(Vec<String>);

impl Drop for KeyboardInteractiveAnswers {
    fn drop(&mut self) {
        for answer in &mut self.0 {
            answer.zeroize();
        }
    }
}

fn map_keyboard_interactive_transport_error(error: russh::Error) -> TransportError {
    match error {
        russh::Error::UnsupportedAuthMethod | russh::Error::NoAuthMethod => {
            TransportError::KeyboardInteractiveRejected
        }
        other => TransportError::from(other),
    }
}

fn map_keyboard_interactive_responder_error(error: TransportError) -> TransportError {
    match error {
        TransportError::Cancelled => TransportError::Cancelled,
        TransportError::HandshakeTimeout => TransportError::HandshakeTimeout,
        _ => TransportError::KeyboardInteractiveResponderFailed,
    }
}

async fn authenticate_keyboard_interactive(
    handle: &mut client::Handle<PinnedHostKeyHandler>,
    user: &str,
    name: &str,
    responder: &Arc<dyn KeyboardInteractiveResponder>,
) -> Result<(), TransportError> {
    let submethods = (!name.trim().is_empty()).then(|| name.to_owned());
    let mut reply = handle
        .authenticate_keyboard_interactive_start(user, submethods)
        .await
        .map_err(map_keyboard_interactive_transport_error)?;
    let mut rounds = 0usize;
    let mut total_answer_bytes = 0usize;
    loop {
        match reply {
            client::KeyboardInteractiveAuthResponse::Success => return Ok(()),
            client::KeyboardInteractiveAuthResponse::Failure { .. } => {
                return Err(TransportError::KeyboardInteractiveRejected);
            }
            client::KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                rounds = rounds.saturating_add(1);
                if rounds > MAX_KEYBOARD_INTERACTIVE_ROUNDS
                    || prompts.len() > MAX_KEYBOARD_INTERACTIVE_PROMPTS
                {
                    return Err(TransportError::KeyboardInteractiveLimitExceeded);
                }
                let mut public_prompts = Vec::with_capacity(prompts.len());
                for prompt in prompts {
                    if prompt.prompt.len() > MAX_KEYBOARD_INTERACTIVE_PROMPT_BYTES {
                        return Err(TransportError::KeyboardInteractiveLimitExceeded);
                    }
                    public_prompts.push(KeyboardInteractivePrompt {
                        prompt: prompt.prompt,
                        echo: prompt.echo,
                    });
                }
                let answers = KeyboardInteractiveAnswers(
                    responder
                        .respond(&public_prompts)
                        .await
                        .map_err(map_keyboard_interactive_responder_error)?,
                );
                if answers.0.len() != public_prompts.len() {
                    return Err(TransportError::KeyboardInteractiveInvalidResponse);
                }
                for answer in &answers.0 {
                    if answer.len() > MAX_KEYBOARD_INTERACTIVE_ANSWER_BYTES {
                        return Err(TransportError::KeyboardInteractiveInvalidResponse);
                    }
                    total_answer_bytes = total_answer_bytes.saturating_add(answer.len());
                    if total_answer_bytes > MAX_KEYBOARD_INTERACTIVE_TOTAL_ANSWER_BYTES {
                        return Err(TransportError::KeyboardInteractiveLimitExceeded);
                    }
                }
                let responses = answers.0.clone();
                drop(answers);
                reply = handle
                    .authenticate_keyboard_interactive_respond(responses)
                    .await
                    .map_err(map_keyboard_interactive_transport_error)?;
            }
        }
    }
}

struct PinnedHostKeyHandler {
    policy: HostKeyPolicy,
    remote_routes: Arc<StdMutex<HashMap<u32, TcpTarget>>>,
    agent_forward: Option<AgentForwardState>,
}

#[derive(Clone)]
struct AgentForwardState {
    socket: Option<PathBuf>,
    binding: Arc<StdMutex<Option<AgentSessionBinding>>>,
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

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let target = self
            .remote_routes
            .lock()
            .ok()
            .and_then(|routes| routes.get(&connected_port).cloned());
        let Some(target) = target else {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        match timeout(
            Duration::from_secs(10),
            TcpStream::connect((target.host(), target.port())),
        )
        .await
        {
            Ok(Ok(mut target_stream)) => {
                reply.accept().await;
                let mut channel_stream = channel.into_stream();
                tokio::spawn(async move {
                    let _ = copy_bidirectional(&mut channel_stream, &mut target_stream).await;
                });
            }
            _ => {
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
            }
        }
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: russh::Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some(state) = self.agent_forward.clone() else {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        reply.accept().await;
        let mut channel_stream = channel.into_stream();
        tokio::spawn(async move {
            let Ok(mut client) = connect_agent_client(state.socket.as_deref()).await else {
                return;
            };
            if let Some(binding) = state
                .binding
                .lock()
                .ok()
                .and_then(|binding| binding.clone())
            {
                let _ = client.bind_session(&binding, true).await;
            }
            let mut agent_stream = client.into_inner();
            let _ = copy_bidirectional(&mut channel_stream, &mut agent_stream).await;
        });
        Ok(())
    }
}

pub struct SshConnection {
    handle: Arc<Mutex<client::Handle<PinnedHostKeyHandler>>>,
    fingerprint: String,
    channel_open_timeout: Duration,
    closed: AtomicBool,
    jump: Option<Arc<SshConnection>>,
    remote_routes: Arc<StdMutex<HashMap<u32, TcpTarget>>>,
    agent_forwarding: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteForwardInfo {
    pub bind_host: String,
    pub bind_port: u16,
}

pub struct RemoteForward {
    info: RemoteForwardInfo,
    target: TcpTarget,
    handle: Arc<Mutex<client::Handle<PinnedHostKeyHandler>>>,
    routes: Arc<StdMutex<HashMap<u32, TcpTarget>>>,
    cancel: CancellationToken,
    closed: AtomicBool,
}

impl fmt::Debug for RemoteForward {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteForward")
            .field("info", &self.info)
            .field("target_host", &self.target.host())
            .field("target_port", &self.target.port())
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl RemoteForward {
    pub fn info(&self) -> &RemoteForwardInfo {
        &self.info
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst) || self.cancel.is_cancelled()
    }

    pub async fn close(&self) -> Result<(), TransportError> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.cancel.cancel();
        if let Ok(mut routes) = self.routes.lock() {
            routes.remove(&u32::from(self.info.bind_port));
        }
        let handle = self.handle.lock().await;
        match handle
            .cancel_tcpip_forward(self.info.bind_host.clone(), u32::from(self.info.bind_port))
            .await
        {
            Ok(()) | Err(russh::Error::SendError) | Err(russh::Error::Disconnect) => Ok(()),
            Err(russh::Error::RequestDenied) => Err(TransportError::ChannelOpenFailed(
                "服务端拒绝取消远程端口转发".to_owned(),
            )),
            Err(error) => Err(TransportError::from(error)),
        }
    }
}

impl Drop for RemoteForward {
    fn drop(&mut self) {
        if let Ok(mut routes) = self.routes.lock() {
            routes.remove(&u32::from(self.info.bind_port));
        }
    }
}

/// Keeps the underlying SSH connection alive for subsystems (SFTP) that
/// outlive the call that opened them.
pub(crate) struct ConnectionGuard {
    _handle: Arc<Mutex<client::Handle<PinnedHostKeyHandler>>>,
    _jump: Option<Arc<SshConnection>>,
}

impl ConnectionGuard {
    fn new(
        handle: Arc<Mutex<client::Handle<PinnedHostKeyHandler>>>,
        jump: Option<Arc<SshConnection>>,
    ) -> Self {
        Self {
            _handle: handle,
            _jump: jump,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub exit_status: Option<u32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

impl fmt::Debug for SshConnection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SshConnection")
            .field("fingerprint", &self.fingerprint)
            .field("closed", &self.closed.load(Ordering::Relaxed))
            .field("jump_hops", &self.jump_hops())
            .field("agent_forwarding", &self.agent_forwarding)
            .finish_non_exhaustive()
    }
}

impl SshConnection {
    pub async fn connect(
        config: &SshConfig,
        cancel: CancellationToken,
    ) -> Result<Self, TransportError> {
        Self::connect_recursive(config, cancel, 0).await
    }

    async fn connect_recursive(
        config: &SshConfig,
        cancel: CancellationToken,
        depth: usize,
    ) -> Result<Self, TransportError> {
        if depth > MAX_PROXY_JUMP_HOPS {
            return Err(TransportError::ProxyJumpLimitExceeded {
                max: MAX_PROXY_JUMP_HOPS,
            });
        }
        let prepared = prepare_auth(&config.auth)?;
        let HostKeyPolicy::PinnedSha256(expected_fingerprint) = &config.host_key;
        let expected_fingerprint = expected_fingerprint.clone();
        let remote_routes = Arc::new(StdMutex::new(HashMap::new()));

        let mut jump_connection = None;
        let socket: Box<dyn TunnelStream> = if let Some(jump_config) = config.jump.as_deref() {
            let jump = Box::pin(Self::connect_recursive(
                jump_config,
                cancel.clone(),
                depth + 1,
            ))
            .await?;
            let target = match TcpTarget::new(config.endpoint.host(), config.endpoint.port()) {
                Ok(target) => target,
                Err(error) => {
                    let _ = jump.close().await;
                    return Err(error);
                }
            };
            let opened = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = jump.close().await;
                    return Err(TransportError::Cancelled);
                }
                result = timeout(
                    config.timeouts.connect,
                    jump.open_tcpip(&target, cancel.clone()),
                ) => match result {
                    Ok(result) => result,
                    Err(_) => Err(TransportError::ConnectTimeout),
                }
            };
            match opened {
                Ok(stream) => {
                    jump_connection = Some(Arc::new(jump));
                    stream
                }
                Err(error) => {
                    let _ = jump.close().await;
                    return Err(error);
                }
            }
        } else {
            let socket = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(
                    config.timeouts.connect,
                    async {
                        match config.outbound_proxy.as_ref() {
                            Some(proxy) => {
                                connect_outbound_proxy(
                                    proxy,
                                    config.endpoint.host(),
                                    config.endpoint.port(),
                                    config.endpoint.user(),
                                    &cancel,
                                )
                                .await
                            }
                            None => {
                                let socket = TcpStream::connect((
                                    config.endpoint.host(),
                                    config.endpoint.port(),
                                ))
                                .await?;
                                socket.set_nodelay(true)?;
                                Ok(Box::new(socket) as Box<dyn TunnelStream>)
                            }
                        }
                    },
                ) => match result {
                    Ok(Ok(socket)) => socket,
                    Ok(Err(error)) => return Err(error),
                    Err(_) => return Err(TransportError::ConnectTimeout),
                }
            };
            socket
        };

        match Self::establish(
            config,
            prepared,
            expected_fingerprint.clone(),
            socket,
            cancel,
            Arc::clone(&remote_routes),
        )
        .await
        {
            Ok(handle) => Ok(Self {
                handle: Arc::new(Mutex::new(handle)),
                fingerprint: expected_fingerprint,
                channel_open_timeout: config.timeouts.channel_open,
                closed: AtomicBool::new(false),
                jump: jump_connection,
                remote_routes,
                agent_forwarding: config.forward_agent,
            }),
            Err(error) => {
                if let Some(jump) = jump_connection {
                    let _ = jump.close().await;
                }
                Err(error)
            }
        }
    }

    async fn establish(
        config: &SshConfig,
        prepared: PreparedAuth,
        expected_fingerprint: String,
        socket: Box<dyn TunnelStream>,
        cancel: CancellationToken,
        remote_routes: Arc<StdMutex<HashMap<u32, TcpTarget>>>,
    ) -> Result<client::Handle<PinnedHostKeyHandler>, TransportError> {
        let mut ssh_config = client::Config::default();
        ssh_config.nodelay = true;
        ssh_config.keepalive_interval = config.timeouts.keepalive_interval;
        ssh_config.keepalive_max = config.timeouts.keepalive_max;
        ssh_config.inactivity_timeout = None;
        let ssh_config = Arc::new(ssh_config);
        let agent_binding = Arc::new(StdMutex::new(None));
        let handler = PinnedHostKeyHandler {
            policy: HostKeyPolicy::PinnedSha256(expected_fingerprint.clone()),
            remote_routes,
            agent_forward: config.forward_agent.then(|| AgentForwardState {
                socket: config.agent_socket.clone(),
                binding: Arc::clone(&agent_binding),
            }),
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
        if config.forward_agent
            && let Ok(mut slot) = agent_binding.lock()
        {
            *slot = handle.agent_session_binding().cloned();
        }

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
                    (
                        SshAuth::PrivateKeyCertificate { .. },
                        PreparedAuth::PrivateKeyCertificate { key, certificate },
                    ) => {
                        let hash = handle
                            .best_supported_rsa_hash()
                            .await
                            .map_err(TransportError::from)?
                            .flatten();
                        let result = handle
                            .authenticate_openssh_cert(
                                user,
                                PrivateKeyWithHashAlg::new(Arc::clone(&key), hash),
                                *certificate,
                            )
                            .await
                            .map_err(TransportError::from)?;
                        if result.success() {
                            Ok(())
                        } else {
                            Err(TransportError::AuthenticationFailed)
                        }
                    }
                    (SshAuth::Agent, PreparedAuth::Agent) => {
                        authenticate_agent(&mut handle, user, config).await
                    }
                    (
                        SshAuth::KeyboardInteractive { name, responder },
                        PreparedAuth::KeyboardInteractive,
                    ) => {
                        authenticate_keyboard_interactive(&mut handle, user, name, responder).await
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
        Ok(handle)
    }

    pub fn pinned_fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn jump_hops(&self) -> usize {
        self.jump.as_ref().map_or(0, |jump| 1 + jump.jump_hops())
    }

    pub async fn open_remote_forward(
        &self,
        bind_host: &str,
        bind_port: u16,
        target: TcpTarget,
        cancel: CancellationToken,
    ) -> Result<RemoteForward, TransportError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(TransportError::Closed);
        }
        let bind_host = normalize_loopback_host(bind_host, "远程转发只能绑定回环地址")?;
        if !is_loopback_target(target.host()) {
            return Err(TransportError::Ssh(
                "远程转发的本机目标必须是回环地址".to_owned(),
            ));
        }
        if self
            .remote_routes
            .lock()
            .map_err(|_| TransportError::Ssh("远程转发表状态不可用".to_owned()))?
            .len()
            >= MAX_REMOTE_FORWARDS
        {
            return Err(TransportError::Ssh(format!(
                "远程转发数量超过上限 {MAX_REMOTE_FORWARDS}"
            )));
        }
        let handle = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            handle = self.handle.lock() => handle,
        };
        let assigned = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                self.channel_open_timeout,
                handle.tcpip_forward(bind_host.clone(), u32::from(bind_port)),
            ) => match result {
                Ok(Ok(port)) => port,
                Ok(Err(russh::Error::RequestDenied)) => {
                    return Err(TransportError::ChannelOpenFailed(
                        "SSH 服务端拒绝了远程端口转发".to_owned(),
                    ));
                }
                Ok(Err(russh::Error::Disconnect)) | Ok(Err(russh::Error::SendError)) => {
                    return Err(TransportError::Closed);
                }
                Ok(Err(error)) => return Err(TransportError::from(error)),
                Err(_) => return Err(TransportError::HandshakeTimeout),
            }
        };
        drop(handle);
        let assigned = if bind_port == 0 {
            assigned
        } else if assigned == 0 {
            u32::from(bind_port)
        } else {
            assigned
        };
        let bind_port = u16::try_from(assigned).map_err(|_| {
            TransportError::ChannelOpenFailed("服务端返回的远程转发端口无效".to_owned())
        })?;
        if bind_port == 0 {
            return Err(TransportError::ChannelOpenFailed(
                "服务端返回的远程转发端口无效".to_owned(),
            ));
        }
        {
            let mut routes = self
                .remote_routes
                .lock()
                .map_err(|_| TransportError::Ssh("远程转发表状态不可用".to_owned()))?;
            if routes.len() >= MAX_REMOTE_FORWARDS {
                return Err(TransportError::Ssh(format!(
                    "远程转发数量超过上限 {MAX_REMOTE_FORWARDS}"
                )));
            }
            if routes
                .insert(u32::from(bind_port), target.clone())
                .is_some()
            {
                return Err(TransportError::ChannelOpenFailed(
                    "远程转发端口已被占用".to_owned(),
                ));
            }
        }
        Ok(RemoteForward {
            info: RemoteForwardInfo {
                bind_host,
                bind_port,
            },
            target,
            handle: Arc::clone(&self.handle),
            routes: Arc::clone(&self.remote_routes),
            cancel: CancellationToken::new(),
            closed: AtomicBool::new(false),
        })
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
        if self.agent_forwarding {
            tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                result = timeout(
                    self.channel_open_timeout,
                    channel.agent_forward(true),
                ) => match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        return Err(TransportError::ChannelOpenFailed(error.to_string()));
                    }
                    Err(_) => return Err(TransportError::HandshakeTimeout),
                }
            };
            await_channel_request(&mut channel, self.channel_open_timeout, &cancel).await?;
        }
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
            ConnectionGuard::new(Arc::clone(&self.handle), self.jump.clone()),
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
        let mut stdout_truncated = false;
        let mut stderr_truncated = false;
        loop {
            let message = tokio::select! {
                _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                message = channel.wait() => message,
            };
            match message {
                Some(russh::ChannelMsg::Data { data }) => {
                    stdout_truncated |= append_bounded(&mut stdout, &data, max_output_bytes);
                }
                Some(russh::ChannelMsg::ExtendedData { data, .. }) => {
                    stderr_truncated |= append_bounded(&mut stderr, &data, max_output_bytes);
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
            stdout_truncated,
            stderr_truncated,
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

fn append_bounded(target: &mut Vec<u8>, data: &[u8], max_output_bytes: usize) -> bool {
    let remaining = max_output_bytes.saturating_sub(target.len());
    if remaining > 0 {
        target.extend_from_slice(&data[..data.len().min(remaining)]);
    }
    data.len() > remaining
}

fn normalize_loopback_host(value: &str, error: &str) -> Result<String, TransportError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "127.0.0.1" | "localhost" => Ok("127.0.0.1".to_owned()),
        "::1" | "[::1]" => Ok("::1".to_owned()),
        _ => Err(TransportError::Ssh(error.to_owned())),
    }
}

fn is_loopback_target(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1" | "[::1]"
    )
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
        if let Some(jump) = &self.jump
            && jump.is_closed().await
        {
            return true;
        }
        let handle = self.handle.lock().await;
        handle.is_closed()
    }

    async fn close(&self) -> Result<(), TransportError> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        if let Ok(mut routes) = self.remote_routes.lock() {
            routes.clear();
        }
        let result = {
            let handle = self.handle.lock().await;
            match handle.disconnect(Disconnect::ByApplication, "", "en").await {
                Ok(()) | Err(russh::Error::SendError) | Err(russh::Error::Disconnect) => Ok(()),
                Err(error) => Err(TransportError::from(error)),
            }
        };
        if let Some(jump) = &self.jump
            && let Err(error) = jump.close().await
            && result.is_ok()
        {
            return Err(error);
        }
        result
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

    #[cfg(unix)]
    use std::net::SocketAddr;
    #[cfg(unix)]
    use std::sync::atomic::AtomicUsize;

    #[cfg(unix)]
    use futures::StreamExt as _;
    #[cfg(unix)]
    use rand::rngs::ThreadRng;
    #[cfg(unix)]
    use russh::keys::{Algorithm, PrivateKey, PublicKey};
    #[cfg(unix)]
    use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
    #[cfg(unix)]
    use russh::{Channel, ChannelId, ChannelOpenFailure};
    #[cfg(unix)]
    use tokio::net::{TcpListener, TcpStream, UnixListener};
    #[cfg(unix)]
    use tokio::task::JoinSet;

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
    fn putty_ppk_private_keys_are_decoded_for_authentication() {
        const PPK_V3_ED25519: &str = "\
PuTTY-User-Key-File-3: ssh-ed25519
Encryption: none
Comment: user@example.com
Public-Lines: 2
AAAAC3NzaC1lZDI1NTE5AAAAILM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XF
Sqti
Private-Lines: 1
AAAAILYGwiLRDBba4WxwpNRRc0cuxhfgXGVpINJuVsCPtZHt
Private-MAC: 94140d0344fad6aa1bf7b71e9c93db11ccac8a232f8a51e11c024869d608c82d
";
        const PPK_V3_ED25519_ENCRYPTED: &str = "\
PuTTY-User-Key-File-3: ssh-ed25519
Encryption: aes256-cbc
Comment: user@example.com
Public-Lines: 2
AAAAC3NzaC1lZDI1NTE5AAAAILM+rvN+ot98qgEN796jTiQfZfG1KaT0PtFDJ/XF
Sqti
Key-Derivation: Argon2id
Argon2-Memory: 8192
Argon2-Passes: 34
Argon2-Parallelism: 1
Argon2-Salt: 63d1d43f7bf7700720496646a2f5ec17
Private-Lines: 1
DyWtExZ3dxFutnb12tIwXBC6kWdozrvP+r6faHKBGDb4+qEar9XBiC0BmGySMHUi
Private-MAC: 52fd00d4ef47ebc506e4e709486c0c6bc0606e24fe2c6cb1b3d168f4da238a66
";
        let prepared = prepare_auth(&SshAuth::private_key(PPK_V3_ED25519, None))
            .expect("PuTTY PPK private key");
        let PreparedAuth::PrivateKey(key) = prepared else {
            panic!("PPK must prepare as a private key");
        };
        assert!(key.algorithm().is_ed25519());

        let encrypted = prepare_auth(&SshAuth::private_key(
            PPK_V3_ED25519_ENCRYPTED,
            Some("123".into()),
        ))
        .expect("passphrase-protected PuTTY PPK");
        assert!(matches!(encrypted, PreparedAuth::PrivateKey(_)));
        for passphrase in [None, Some("wrong".into())] {
            assert_eq!(
                prepare_auth(&SshAuth::private_key(PPK_V3_ED25519_ENCRYPTED, passphrase,)).err(),
                Some(TransportError::InvalidCredentials)
            );
        }
    }

    #[test]
    fn agent_auth_config_debug_and_identity_filter_validation() {
        let config = SshConfig::new(
            SshEndpoint::new("host", 22, "root").unwrap(),
            SshAuth::Agent,
            HostKeyPolicy::pinned_sha256(format!("SHA256:{}", "A".repeat(43))).unwrap(),
        )
        .unwrap()
        .with_identities_only(true)
        .with_agent_identity(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl",
        )
        .with_agent_socket("/tmp/orbit-secret-agent.sock");
        assert!(config.identities_only);
        let debug = format!("{config:?}");
        assert!(debug.contains("Agent"));
        assert!(debug.contains("identities_only: true"));
        assert!(!debug.contains("orbit-secret-agent"));
        assert!(!debug.contains("AAAAC3NzaC1lZDI1NTE5"));
        assert!(parse_agent_identity_filter(&format!("SHA256:{}", "A".repeat(43))).is_ok());
        assert!(parse_agent_identity_filter("not-a-key").is_err());
        assert!(parse_agent_identity_filter("SHA256:short").is_err());
    }

    #[cfg(unix)]
    struct MockAgent {
        _dir: tempfile::TempDir,
        socket: PathBuf,
        task: tokio::task::JoinHandle<()>,
    }

    #[cfg(unix)]
    impl Drop for MockAgent {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    #[cfg(unix)]
    async fn start_mock_agent(keys: &[PrivateKey]) -> MockAgent {
        let dir = tempfile::tempdir().expect("agent tempdir");
        let socket = dir.path().join("agent.sock");
        let listener = UnixListener::bind(&socket).expect("bind mock agent");
        let stream = futures::stream::unfold(listener, |listener| async move {
            let accepted = listener.accept().await.map(|(stream, _)| stream);
            Some((accepted, listener))
        })
        .boxed();
        let task = tokio::spawn(async move {
            let _ = russh::keys::agent::server::serve(stream, ()).await;
        });
        for key in keys {
            let mut admin = AgentClient::connect_uds(&socket)
                .await
                .expect("connect admin agent");
            admin
                .add_identity(key, &[])
                .await
                .expect("add agent identity");
        }
        MockAgent {
            _dir: dir,
            socket,
            task,
        }
    }

    #[cfg(unix)]
    struct MockSshServer {
        address: SocketAddr,
        fingerprint: String,
        attempts: Arc<AtomicUsize>,
        observed: Arc<StdMutex<Vec<String>>>,
        cancel: CancellationToken,
    }

    #[cfg(unix)]
    impl Drop for MockSshServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    #[cfg(unix)]
    impl MockSshServer {
        async fn start(accepted: PublicKey, mut rng: ThreadRng) -> Self {
            let host_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("host key");
            let fingerprint = host_key_fingerprint(host_key.public_key());
            let mut config = server::Config::default();
            config.keys = vec![host_key];
            config.auth_rejection_time = Duration::from_millis(5);
            config.auth_rejection_time_initial = Some(Duration::from_millis(5));
            config.inactivity_timeout = Some(Duration::from_secs(20));
            config.preferred = russh::Preferred {
                kex: std::borrow::Cow::Owned(vec![russh::kex::CURVE25519]),
                ..Default::default()
            };
            let config = Arc::new(config);
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind mock ssh");
            let address = listener.local_addr().expect("mock ssh address");
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let attempts = Arc::new(AtomicUsize::new(0));
            let observed = Arc::new(StdMutex::new(Vec::new()));
            let accepted = Arc::new(accepted);
            let server_attempts = Arc::clone(&attempts);
            let server_observed = Arc::clone(&observed);
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted_conn = listener.accept() => match accepted_conn {
                            Ok((socket, _)) => {
                                let config = Arc::clone(&config);
                                let accepted = Arc::clone(&accepted);
                                let attempts = Arc::clone(&server_attempts);
                                let observed = Arc::clone(&server_observed);
                                tasks.spawn(async move {
                                    let handler = MockSshHandler {
                                        accepted,
                                        attempts,
                                        observed,
                                        shell_channels: std::collections::HashSet::new(),
                                    };
                                    if let Ok((_handle, session)) =
                                        server::start_stream(config, socket, handler).await
                                    {
                                        let _ = session.await;
                                    }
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
                fingerprint,
                attempts,
                observed,
                cancel,
            }
        }

        fn reset_attempts(&self) {
            self.attempts.store(0, Ordering::SeqCst);
            self.observed.lock().expect("observed lock").clear();
        }

        fn observed_fingerprints(&self) -> Vec<String> {
            self.observed.lock().expect("observed lock").clone()
        }
    }

    #[cfg(unix)]
    struct MockSshHandler {
        accepted: Arc<PublicKey>,
        attempts: Arc<AtomicUsize>,
        observed: Arc<StdMutex<Vec<String>>>,
        shell_channels: std::collections::HashSet<ChannelId>,
    }

    #[cfg(unix)]
    impl server::Handler for MockSshHandler {
        type Error = russh::Error;

        async fn auth_publickey_offered(
            &mut self,
            _user: &str,
            offer: server::PublicKeyOffer<'_>,
        ) -> Result<Auth, Self::Error> {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut observed) = self.observed.lock() {
                observed.push(host_key_fingerprint(offer.public_key));
            }
            if self.accepted.key_data() == offer.public_key.key_data() {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
        }

        async fn auth_publickey(
            &mut self,
            _user: &str,
            key: server::VerifiedPublicKey<'_>,
        ) -> Result<Auth, Self::Error> {
            if self.accepted.key_data() == key.public_key.key_data() {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: Channel<Msg>,
            host_to_connect: &str,
            port_to_connect: u32,
            _originator_address: &str,
            _originator_port: u32,
            reply: ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            if !matches!(host_to_connect, "127.0.0.1" | "localhost" | "::1")
                || port_to_connect == 0
                || port_to_connect > u32::from(u16::MAX)
            {
                reply
                    .reject(ChannelOpenFailure::AdministrativelyProhibited)
                    .await;
                return Ok(());
            }
            match TcpStream::connect((host_to_connect, port_to_connect as u16)).await {
                Ok(mut target) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    tokio::spawn(async move {
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut target).await;
                    });
                    Ok(())
                }
                Err(_) => {
                    reply.reject(ChannelOpenFailure::ConnectFailed).await;
                    Ok(())
                }
            }
        }

        async fn channel_open_session(
            &mut self,
            _channel: Channel<Msg>,
            reply: ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn shell_request(
            &mut self,
            channel: ChannelId,
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            self.shell_channels.insert(channel);
            session.channel_success(channel)?;
            Ok(())
        }
    }

    #[cfg(unix)]
    fn agent_test_config(server: &MockSshServer, socket: &Path) -> SshConfig {
        SshConfig::new(
            SshEndpoint::new("127.0.0.1", server.address.port(), "ops").expect("endpoint"),
            SshAuth::Agent,
            HostKeyPolicy::pinned_sha256(server.fingerprint.clone()).expect("pin"),
        )
        .expect("config")
        .with_agent_socket(socket.to_path_buf())
        .with_timeouts(SshTimeouts {
            connect: Duration::from_secs(5),
            handshake: Duration::from_secs(5),
            ..SshTimeouts::default()
        })
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ssh_agent_auth_retries_identities_and_applies_identity_filters() {
        let first_key =
            PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("first key");
        let second_key =
            PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("second key");
        let agent = start_mock_agent(&[first_key, second_key]).await;
        let mut probe = AgentClient::connect_uds(&agent.socket)
            .await
            .expect("probe agent");
        let identities = probe.request_identities().await.expect("agent identities");
        assert_eq!(identities.len(), 2);
        let first_fingerprint = identities[0]
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let second_public = identities[1].public_key().into_owned();
        let second_fingerprint = host_key_fingerprint(&second_public);
        let second_openssh = second_public.to_openssh().expect("openssh public key");
        let server = MockSshServer::start(second_public, rand::rng()).await;

        let connection = SshConnection::connect(
            &agent_test_config(&server, &agent.socket),
            CancellationToken::new(),
        )
        .await
        .expect("agent auth should try both identities");
        assert_eq!(server.attempts.load(Ordering::SeqCst), 2);
        assert_eq!(
            server.observed_fingerprints(),
            vec![first_fingerprint.clone(), second_fingerprint.clone()]
        );
        connection.close().await.expect("close");

        server.reset_attempts();
        let filtered = agent_test_config(&server, &agent.socket)
            .with_agent_identity(second_openssh)
            .with_identities_only(true);
        let connection = SshConnection::connect(&filtered, CancellationToken::new())
            .await
            .expect("filtered agent auth");
        assert_eq!(server.attempts.load(Ordering::SeqCst), 1);
        assert_eq!(
            server.observed_fingerprints(),
            vec![second_fingerprint.clone()]
        );
        connection.close().await.expect("close");

        server.reset_attempts();
        let fingerprint_filtered = agent_test_config(&server, &agent.socket)
            .with_agent_identity(second_fingerprint.clone())
            .with_identities_only(true);
        let connection = SshConnection::connect(&fingerprint_filtered, CancellationToken::new())
            .await
            .expect("fingerprint filtered agent auth");
        assert_eq!(server.attempts.load(Ordering::SeqCst), 1);
        assert_eq!(server.observed_fingerprints(), vec![second_fingerprint]);
        connection.close().await.expect("close");

        server.reset_attempts();
        let other_key =
            PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("other key");
        let missing_identity = agent_test_config(&server, &agent.socket)
            .with_agent_identity(
                other_key
                    .public_key()
                    .to_openssh()
                    .expect("other openssh key"),
            )
            .with_identities_only(true);
        let error = SshConnection::connect(&missing_identity, CancellationToken::new())
            .await
            .expect_err("missing identity must fail");
        assert_eq!(error, TransportError::SshAgentIdentityNotFound);
        assert_eq!(server.attempts.load(Ordering::SeqCst), 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ssh_agent_auth_maps_rejection_unavailable_and_uses_independent_hop_agents() {
        let jump_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("jump key");
        let target_key =
            PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("target key");
        let jump_public = jump_key.public_key().clone();
        let target_public = target_key.public_key().clone();
        let rejected_key =
            PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("rejected key");

        let rejected_agent = start_mock_agent(&[rejected_key]).await;
        let rejected_server = MockSshServer::start(target_public.clone(), rand::rng()).await;
        let error = SshConnection::connect(
            &agent_test_config(&rejected_server, &rejected_agent.socket),
            CancellationToken::new(),
        )
        .await
        .expect_err("server should reject the only agent identity");
        assert_eq!(error, TransportError::AuthenticationFailed);
        assert_eq!(rejected_server.attempts.load(Ordering::SeqCst), 1);

        let missing_dir = tempfile::tempdir().expect("missing agent tempdir");
        let missing_socket = missing_dir.path().join("secret-missing-agent.sock");
        let unavailable_server = MockSshServer::start(target_public.clone(), rand::rng()).await;
        let error = SshConnection::connect(
            &agent_test_config(&unavailable_server, &missing_socket),
            CancellationToken::new(),
        )
        .await
        .expect_err("missing agent socket must fail");
        assert_eq!(error, TransportError::SshAgentUnavailable);
        let error_text = format!("{error} {error:?}");
        assert!(!error_text.contains("secret-missing-agent"), "{error_text}");
        assert_eq!(unavailable_server.attempts.load(Ordering::SeqCst), 0);

        let jump_agent = start_mock_agent(&[jump_key]).await;
        let target_agent = start_mock_agent(&[target_key]).await;
        let jump_server = MockSshServer::start(jump_public, rand::rng()).await;
        let target_server = MockSshServer::start(target_public.clone(), rand::rng()).await;

        let jump_key_openssh = {
            let mut probe = AgentClient::connect_uds(&jump_agent.socket)
                .await
                .expect("probe jump agent");
            let identities = probe.request_identities().await.expect("jump identities");
            identities[0]
                .public_key()
                .to_openssh()
                .expect("jump openssh key")
        };
        let target_fingerprint = host_key_fingerprint(&target_public);
        let jump_config = agent_test_config(&jump_server, &jump_agent.socket)
            .with_agent_identity(jump_key_openssh)
            .with_identities_only(true);
        let target_config = agent_test_config(&target_server, &target_agent.socket)
            .with_agent_identity(target_fingerprint)
            .with_identities_only(true);
        let chained = target_config.via(jump_config);

        for _ in 0..2 {
            let connection = SshConnection::connect(&chained, CancellationToken::new())
                .await
                .expect("agent-authenticated jump chain");
            assert_eq!(connection.jump_hops(), 1);
            connection.close().await.expect("close");
        }
        assert_eq!(jump_server.attempts.load(Ordering::SeqCst), 2);
        assert_eq!(target_server.attempts.load(Ordering::SeqCst), 2);
    }

    struct DummyResponder;

    #[async_trait]
    impl KeyboardInteractiveResponder for DummyResponder {
        async fn respond(
            &self,
            _prompts: &[KeyboardInteractivePrompt],
        ) -> Result<Vec<String>, TransportError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn keyboard_interactive_auth_debug_redacts_responder_and_validates_name() {
        let auth = SshAuth::keyboard_interactive("mfa", Arc::new(DummyResponder));
        let debug = format!("{auth:?}");
        assert!(debug.contains("KeyboardInteractive"));
        assert!(debug.contains("mfa"));
        assert!(debug.contains("[RESPONDER]"));
        let invalid = SshAuth::keyboard_interactive("bad\nname", Arc::new(DummyResponder));
        assert!(validate_auth(&invalid).is_err());
        let config = SshConfig::new(
            SshEndpoint::new("host", 22, "root").unwrap(),
            auth,
            HostKeyPolicy::pinned_sha256(format!("SHA256:{}", "A".repeat(43))).unwrap(),
        )
        .unwrap();
        assert!(!format!("{config:?}").contains("DummyResponder"));
    }

    #[cfg(unix)]
    #[derive(Clone)]
    struct KiRound {
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
        expected: Vec<String>,
    }

    #[cfg(unix)]
    impl KiRound {
        fn new(
            name: &str,
            instructions: &str,
            prompts: &[(&str, bool)],
            expected: &[&str],
        ) -> Self {
            Self {
                name: name.to_owned(),
                instructions: instructions.to_owned(),
                prompts: prompts
                    .iter()
                    .map(|(prompt, echo)| ((*prompt).to_owned(), *echo))
                    .collect(),
                expected: expected.iter().map(|answer| (*answer).to_owned()).collect(),
            }
        }
    }

    #[cfg(unix)]
    #[derive(Clone)]
    struct KiScenario {
        rounds: Arc<Vec<KiRound>>,
        accept: bool,
        always_partial: bool,
        received_submethods: Arc<StdMutex<Vec<String>>>,
        received_answers: Arc<StdMutex<Vec<Vec<String>>>>,
    }

    #[cfg(unix)]
    impl KiScenario {
        fn new(rounds: Vec<KiRound>) -> Self {
            Self {
                rounds: Arc::new(rounds),
                accept: true,
                always_partial: false,
                received_submethods: Arc::new(StdMutex::new(Vec::new())),
                received_answers: Arc::new(StdMutex::new(Vec::new())),
            }
        }

        fn reject(rounds: Vec<KiRound>) -> Self {
            Self {
                accept: false,
                ..Self::new(rounds)
            }
        }

        fn always_partial(rounds: Vec<KiRound>) -> Self {
            Self {
                always_partial: true,
                ..Self::new(rounds)
            }
        }
    }

    #[cfg(unix)]
    struct MockKiServer {
        address: SocketAddr,
        fingerprint: String,
        scenario: KiScenario,
        cancel: CancellationToken,
    }

    #[cfg(unix)]
    impl Drop for MockKiServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    #[cfg(unix)]
    impl MockKiServer {
        async fn start(scenario: KiScenario, mut rng: ThreadRng) -> Self {
            let host_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("host key");
            let fingerprint = host_key_fingerprint(host_key.public_key());
            let mut config = server::Config::default();
            config.keys = vec![host_key];
            config.auth_rejection_time = Duration::from_millis(5);
            config.auth_rejection_time_initial = Some(Duration::from_millis(5));
            config.inactivity_timeout = Some(Duration::from_secs(20));
            config.preferred = russh::Preferred {
                kex: std::borrow::Cow::Owned(vec![russh::kex::CURVE25519]),
                ..Default::default()
            };
            let config = Arc::new(config);
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind mock ki ssh");
            let address = listener.local_addr().expect("mock ki address");
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let handler_scenario = scenario.clone();
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = listener.accept() => match accepted {
                            Ok((socket, _)) => {
                                let config = Arc::clone(&config);
                                let scenario = handler_scenario.clone();
                                tasks.spawn(async move {
                                    let handler = MockKiHandler { scenario, round: 0 };
                                    if let Ok((_handle, session)) =
                                        server::start_stream(config, socket, handler).await
                                    {
                                        let _ = session.await;
                                    }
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
                fingerprint,
                scenario,
                cancel,
            }
        }
    }

    #[cfg(unix)]
    struct MockKiHandler {
        scenario: KiScenario,
        round: usize,
    }

    #[cfg(unix)]
    fn ki_partial(round: &KiRound) -> Auth {
        Auth::Partial {
            name: std::borrow::Cow::Owned(round.name.clone()),
            instructions: std::borrow::Cow::Owned(round.instructions.clone()),
            prompts: std::borrow::Cow::Owned(
                round
                    .prompts
                    .iter()
                    .map(|(prompt, echo)| (std::borrow::Cow::Owned(prompt.clone()), *echo))
                    .collect(),
            ),
        }
    }

    #[cfg(unix)]
    impl server::Handler for MockKiHandler {
        type Error = russh::Error;

        async fn auth_keyboard_interactive<'a>(
            &'a mut self,
            _user: &str,
            submethods: &str,
            response: Option<server::Response<'a>>,
        ) -> Result<Auth, Self::Error> {
            if let Ok(mut received) = self.scenario.received_submethods.lock() {
                received.push(submethods.to_owned());
            }
            if self.scenario.always_partial {
                if let Some(response) = response {
                    let answers = response
                        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                        .collect::<Vec<_>>();
                    if let Ok(mut received) = self.scenario.received_answers.lock() {
                        received.push(answers);
                    }
                }
                let Some(first_round) = self.scenario.rounds.first() else {
                    return Ok(Auth::reject());
                };
                return Ok(ki_partial(first_round));
            }
            let Some(round) = self.scenario.rounds.get(self.round) else {
                return Ok(Auth::reject());
            };
            match response {
                None => Ok(ki_partial(round)),
                Some(response) => {
                    let answers = response
                        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                        .collect::<Vec<_>>();
                    if let Ok(mut received) = self.scenario.received_answers.lock() {
                        received.push(answers.clone());
                    }
                    if !self.scenario.accept || answers != round.expected {
                        return Ok(Auth::reject());
                    }
                    self.round += 1;
                    if let Some(next_round) = self.scenario.rounds.get(self.round) {
                        Ok(ki_partial(next_round))
                    } else {
                        Ok(Auth::Accept)
                    }
                }
            }
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: Channel<Msg>,
            host_to_connect: &str,
            port_to_connect: u32,
            _originator_address: &str,
            _originator_port: u32,
            reply: ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            if !matches!(host_to_connect, "127.0.0.1" | "localhost" | "::1")
                || port_to_connect == 0
                || port_to_connect > u32::from(u16::MAX)
            {
                reply
                    .reject(ChannelOpenFailure::AdministrativelyProhibited)
                    .await;
                return Ok(());
            }
            match TcpStream::connect((host_to_connect, port_to_connect as u16)).await {
                Ok(mut target) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    tokio::spawn(async move {
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut target).await;
                    });
                    Ok(())
                }
                Err(_) => {
                    reply.reject(ChannelOpenFailure::ConnectFailed).await;
                    Ok(())
                }
            }
        }
    }

    #[cfg(unix)]
    type ScriptedResponderFn =
        fn(usize, &[KeyboardInteractivePrompt]) -> Result<Vec<String>, TransportError>;

    #[cfg(unix)]
    struct FnResponder {
        calls: AtomicUsize,
        seen: StdMutex<Vec<Vec<KeyboardInteractivePrompt>>>,
        respond: ScriptedResponderFn,
    }

    #[cfg(unix)]
    impl FnResponder {
        fn new(respond: ScriptedResponderFn) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                seen: StdMutex::new(Vec::new()),
                respond,
            }
        }
    }

    #[cfg(unix)]
    #[async_trait]
    impl KeyboardInteractiveResponder for FnResponder {
        async fn respond(
            &self,
            prompts: &[KeyboardInteractivePrompt],
        ) -> Result<Vec<String>, TransportError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut seen) = self.seen.lock() {
                seen.push(prompts.to_vec());
            }
            (self.respond)(call, prompts)
        }
    }

    #[cfg(unix)]
    struct BlockingResponder {
        started: Arc<tokio::sync::Notify>,
    }

    #[cfg(unix)]
    #[async_trait]
    impl KeyboardInteractiveResponder for BlockingResponder {
        async fn respond(
            &self,
            _prompts: &[KeyboardInteractivePrompt],
        ) -> Result<Vec<String>, TransportError> {
            self.started.notify_one();
            std::future::pending::<Result<Vec<String>, TransportError>>().await
        }
    }

    #[cfg(unix)]
    fn ki_test_config(
        server: &MockKiServer,
        name: &str,
        responder: Arc<dyn KeyboardInteractiveResponder>,
    ) -> SshConfig {
        SshConfig::new(
            SshEndpoint::new("127.0.0.1", server.address.port(), "ops").expect("endpoint"),
            SshAuth::keyboard_interactive(name, responder),
            HostKeyPolicy::pinned_sha256(server.fingerprint.clone()).expect("pin"),
        )
        .expect("config")
        .with_timeouts(SshTimeouts {
            connect: Duration::from_secs(5),
            handshake: Duration::from_secs(5),
            ..SshTimeouts::default()
        })
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn keyboard_interactive_supports_multiple_rounds_and_fields() {
        let scenario = KiScenario::new(vec![
            KiRound::new(
                "Password",
                "Enter password",
                &[("Password: ", false)],
                &["pw-secret"],
            ),
            KiRound::new(
                "MFA",
                "Enter OTP",
                &[("OTP code: ", true), ("PIN: ", false)],
                &["123456", "9999"],
            ),
        ]);
        let server = MockKiServer::start(scenario.clone(), rand::rng()).await;
        let responder = Arc::new(FnResponder::new(|call, prompts| match call {
            0 => {
                assert_eq!(prompts.len(), 1);
                assert_eq!(prompts[0].prompt, "Password: ");
                assert!(!prompts[0].echo);
                Ok(vec!["pw-secret".to_owned()])
            }
            1 => {
                assert_eq!(prompts.len(), 2);
                assert_eq!(prompts[0].prompt, "OTP code: ");
                assert!(prompts[0].echo);
                assert_eq!(prompts[1].prompt, "PIN: ");
                assert!(!prompts[1].echo);
                Ok(vec!["123456".to_owned(), "9999".to_owned()])
            }
            _ => Err(TransportError::InvalidCredentials),
        }));
        let config = ki_test_config(&server, "mfa", responder.clone());
        let debug = format!("{config:?}");
        assert!(debug.contains("KeyboardInteractive"));
        assert!(debug.contains("mfa"));
        assert!(!debug.contains("pw-secret"));
        let connection = SshConnection::connect(&config, CancellationToken::new())
            .await
            .expect("keyboard-interactive auth");
        connection.close().await.expect("close");
        assert_eq!(responder.calls.load(Ordering::SeqCst), 2);
        assert_eq!(responder.seen.lock().expect("seen prompts").len(), 2);
        assert_eq!(
            server
                .scenario
                .received_answers
                .lock()
                .expect("received answers")
                .as_slice(),
            [
                vec!["pw-secret".to_owned()],
                vec!["123456".to_owned(), "9999".to_owned()]
            ]
        );
        assert!(
            server
                .scenario
                .received_submethods
                .lock()
                .expect("submethods")
                .iter()
                .all(|submethods| submethods == "mfa")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn keyboard_interactive_maps_rejection_and_invalid_responder_results() {
        let rejected_server = MockKiServer::start(
            KiScenario::reject(vec![KiRound::new(
                "MFA",
                "",
                &[("Password: ", false)],
                &["right-password"],
            )]),
            rand::rng(),
        )
        .await;
        let wrong_responder = Arc::new(FnResponder::new(|_, _| {
            Ok(vec!["wrong-password".to_owned()])
        }));
        let error = SshConnection::connect(
            &ki_test_config(&rejected_server, "mfa", wrong_responder),
            CancellationToken::new(),
        )
        .await
        .expect_err("server must reject wrong answer");
        assert_eq!(error, TransportError::KeyboardInteractiveRejected);

        let mismatch_server = MockKiServer::start(
            KiScenario::new(vec![KiRound::new(
                "MFA",
                "",
                &[("Password: ", false)],
                &["right-password"],
            )]),
            rand::rng(),
        )
        .await;
        let mismatch_responder = Arc::new(FnResponder::new(|_, _| {
            Ok(vec!["super-secret-answer".to_owned(), "extra".to_owned()])
        }));
        let error = SshConnection::connect(
            &ki_test_config(&mismatch_server, "mfa", mismatch_responder),
            CancellationToken::new(),
        )
        .await
        .expect_err("mismatched response count must fail");
        assert_eq!(error, TransportError::KeyboardInteractiveInvalidResponse);
        assert!(!format!("{error} {error:?}").contains("super-secret-answer"));

        let too_long_server = MockKiServer::start(
            KiScenario::new(vec![KiRound::new(
                "MFA",
                "",
                &[("Password: ", false)],
                &["right-password"],
            )]),
            rand::rng(),
        )
        .await;
        let too_long_responder = Arc::new(FnResponder::new(|_, _| {
            Ok(vec!["x".repeat(MAX_KEYBOARD_INTERACTIVE_ANSWER_BYTES + 1)])
        }));
        let error = SshConnection::connect(
            &ki_test_config(&too_long_server, "mfa", too_long_responder),
            CancellationToken::new(),
        )
        .await
        .expect_err("oversized answer must fail");
        assert_eq!(error, TransportError::KeyboardInteractiveInvalidResponse);

        let failing_responder = Arc::new(FnResponder::new(|_, _| {
            Err(TransportError::InvalidCredentials)
        }));
        let error = SshConnection::connect(
            &ki_test_config(&rejected_server, "mfa", failing_responder),
            CancellationToken::new(),
        )
        .await
        .expect_err("responder error must be mapped");
        assert_eq!(error, TransportError::KeyboardInteractiveResponderFailed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn keyboard_interactive_enforces_round_prompt_and_answer_limits() {
        let rounds_server = MockKiServer::start(
            KiScenario::always_partial(vec![KiRound::new(
                "MFA",
                "",
                &[("Password: ", false)],
                &["ok"],
            )]),
            rand::rng(),
        )
        .await;
        let responder = Arc::new(FnResponder::new(|_, prompts| {
            Ok(vec![prompts[0].prompt.clone()])
        }));
        let error = SshConnection::connect(
            &ki_test_config(&rounds_server, "mfa", responder.clone()),
            CancellationToken::new(),
        )
        .await
        .expect_err("too many rounds must fail");
        assert_eq!(error, TransportError::KeyboardInteractiveLimitExceeded);
        assert_eq!(
            responder.calls.load(Ordering::SeqCst),
            MAX_KEYBOARD_INTERACTIVE_ROUNDS
        );
        assert_eq!(rounds_server.scenario.rounds[0].prompts[0].0, "Password: ");

        let mut prompts = Vec::new();
        for index in 0..=MAX_KEYBOARD_INTERACTIVE_PROMPTS {
            prompts.push((format!("Prompt {index}: "), false));
        }
        let prompt_round = KiRound {
            name: "MFA".to_owned(),
            instructions: String::new(),
            prompts,
            expected: Vec::new(),
        };
        let prompt_server =
            MockKiServer::start(KiScenario::new(vec![prompt_round]), rand::rng()).await;
        let prompt_responder = Arc::new(FnResponder::new(|_, _| Ok(Vec::new())));
        let error = SshConnection::connect(
            &ki_test_config(&prompt_server, "mfa", prompt_responder.clone()),
            CancellationToken::new(),
        )
        .await
        .expect_err("too many prompts must fail");
        assert_eq!(error, TransportError::KeyboardInteractiveLimitExceeded);
        assert_eq!(prompt_responder.calls.load(Ordering::SeqCst), 0);

        let mut long_prompt_round = KiRound::new("MFA", "", &[("placeholder", false)], &["ok"]);
        long_prompt_round.prompts[0].0 = "p".repeat(MAX_KEYBOARD_INTERACTIVE_PROMPT_BYTES + 1);
        let long_prompt_server =
            MockKiServer::start(KiScenario::new(vec![long_prompt_round]), rand::rng()).await;
        let long_prompt_responder = Arc::new(FnResponder::new(|_, _| Ok(vec!["ok".to_owned()])));
        let error = SshConnection::connect(
            &ki_test_config(&long_prompt_server, "mfa", long_prompt_responder.clone()),
            CancellationToken::new(),
        )
        .await
        .expect_err("oversized prompt must fail");
        assert_eq!(error, TransportError::KeyboardInteractiveLimitExceeded);
        assert_eq!(long_prompt_responder.calls.load(Ordering::SeqCst), 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn keyboard_interactive_cancellation_and_timeout_abort_pending_responder() {
        let scenario = KiScenario::new(vec![KiRound::new(
            "MFA",
            "",
            &[("Password: ", false)],
            &["ok"],
        )]);
        let server = MockKiServer::start(scenario.clone(), rand::rng()).await;
        let started = Arc::new(tokio::sync::Notify::new());
        let responder = Arc::new(BlockingResponder {
            started: Arc::clone(&started),
        });
        let config = ki_test_config(&server, "mfa", responder);
        let cancel = CancellationToken::new();
        let task = tokio::spawn({
            let config = config.clone();
            let cancel = cancel.clone();
            async move { SshConnection::connect(&config, cancel).await.map(|_| ()) }
        });
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("responder started");
        cancel.cancel();
        let error = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("connect task timed out")
            .expect("join connect task")
            .expect_err("cancelled auth must fail");
        assert_eq!(error, TransportError::Cancelled);

        let timeout_server = MockKiServer::start(scenario, rand::rng()).await;
        let timeout_started = Arc::new(tokio::sync::Notify::new());
        let timeout_responder = Arc::new(BlockingResponder {
            started: Arc::clone(&timeout_started),
        });
        let timeout_config = ki_test_config(&timeout_server, "mfa", timeout_responder)
            .with_timeouts(SshTimeouts {
                connect: Duration::from_secs(2),
                handshake: Duration::from_millis(150),
                ..SshTimeouts::default()
            });
        let error = SshConnection::connect(&timeout_config, CancellationToken::new())
            .await
            .expect_err("timed out auth must fail");
        assert_eq!(error, TransportError::HandshakeTimeout);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn keyboard_interactive_runs_independently_per_jump_hop() {
        let jump_server = MockKiServer::start(
            KiScenario::new(vec![KiRound::new(
                "jump",
                "",
                &[("Jump code: ", false)],
                &["jump-ok"],
            )]),
            rand::rng(),
        )
        .await;
        let target_server = MockKiServer::start(
            KiScenario::new(vec![KiRound::new(
                "target",
                "",
                &[("Target code: ", false)],
                &["target-ok"],
            )]),
            rand::rng(),
        )
        .await;
        let jump_responder = Arc::new(FnResponder::new(|_, prompts| {
            assert_eq!(prompts[0].prompt, "Jump code: ");
            Ok(vec!["jump-ok".to_owned()])
        }));
        let target_responder = Arc::new(FnResponder::new(|_, prompts| {
            assert_eq!(prompts[0].prompt, "Target code: ");
            Ok(vec!["target-ok".to_owned()])
        }));
        let jump_config = ki_test_config(&jump_server, "jump", jump_responder.clone());
        let target_config =
            ki_test_config(&target_server, "target", target_responder.clone()).via(jump_config);
        let connection = SshConnection::connect(&target_config, CancellationToken::new())
            .await
            .expect("keyboard-interactive jump chain");
        assert_eq!(connection.jump_hops(), 1);
        connection.close().await.expect("close");
        assert_eq!(jump_responder.calls.load(Ordering::SeqCst), 1);
        assert_eq!(target_responder.calls.load(Ordering::SeqCst), 1);
        assert!(
            jump_server
                .scenario
                .received_submethods
                .lock()
                .expect("jump submethods")
                .iter()
                .all(|value| value == "jump")
        );
        assert!(
            target_server
                .scenario
                .received_submethods
                .lock()
                .expect("target submethods")
                .iter()
                .all(|value| value == "target")
        );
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

    #[cfg(unix)]
    struct RemoteForwardTestHandler {
        assigned_port: u32,
        forwarded: Arc<StdMutex<Vec<(String, u32)>>>,
        canceled: Arc<StdMutex<Vec<(String, u32)>>>,
        handle: Arc<StdMutex<Option<server::Handle>>>,
    }

    #[cfg(unix)]
    impl server::Handler for RemoteForwardTestHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _user: &str,
            _password: &str,
        ) -> Result<Auth, Self::Error> {
            Ok(Auth::Accept)
        }

        async fn tcpip_forward(
            &mut self,
            address: &str,
            port: &mut u32,
            session: &mut Session,
        ) -> Result<bool, Self::Error> {
            *port = if *port == 0 {
                self.assigned_port
            } else {
                *port
            };
            if let Ok(mut forwarded) = self.forwarded.lock() {
                forwarded.push((address.to_owned(), *port));
            }
            if let Ok(mut slot) = self.handle.lock() {
                *slot = Some(session.handle());
            }
            Ok(true)
        }

        async fn cancel_tcpip_forward(
            &mut self,
            address: &str,
            port: u32,
            _session: &mut Session,
        ) -> Result<bool, Self::Error> {
            if let Ok(mut canceled) = self.canceled.lock() {
                canceled.push((address.to_owned(), port));
            }
            Ok(true)
        }
    }

    #[cfg(unix)]
    struct RemoteForwardTestServer {
        address: SocketAddr,
        fingerprint: String,
        cancel: CancellationToken,
        forwarded: Arc<StdMutex<Vec<(String, u32)>>>,
        canceled: Arc<StdMutex<Vec<(String, u32)>>>,
        handle: Arc<StdMutex<Option<server::Handle>>>,
    }

    #[cfg(unix)]
    impl Drop for RemoteForwardTestServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    #[cfg(unix)]
    impl RemoteForwardTestServer {
        async fn start(assigned_port: u32, mut rng: ThreadRng) -> Self {
            let host_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("host key");
            let fingerprint = host_key_fingerprint(host_key.public_key());
            let mut config = server::Config::default();
            config.keys = vec![host_key];
            config.auth_rejection_time = Duration::from_millis(5);
            config.auth_rejection_time_initial = Some(Duration::from_millis(5));
            config.inactivity_timeout = Some(Duration::from_secs(20));
            config.preferred = russh::Preferred {
                kex: std::borrow::Cow::Owned(vec![russh::kex::CURVE25519]),
                ..Default::default()
            };
            let config = Arc::new(config);
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind remote forward mock ssh");
            let address = listener.local_addr().expect("remote forward mock address");
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let forwarded = Arc::new(StdMutex::new(Vec::new()));
            let canceled = Arc::new(StdMutex::new(Vec::new()));
            let handle = Arc::new(StdMutex::new(None));
            let handler_forwarded = Arc::clone(&forwarded);
            let handler_canceled = Arc::clone(&canceled);
            let handler_slot = Arc::clone(&handle);
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = listener.accept() => match accepted {
                            Ok((socket, _)) => {
                                let config = Arc::clone(&config);
                                let forwarded = Arc::clone(&handler_forwarded);
                                let canceled = Arc::clone(&handler_canceled);
                                let handle = Arc::clone(&handler_slot);
                                tasks.spawn(async move {
                                    let handler = RemoteForwardTestHandler {
                                        assigned_port,
                                        forwarded,
                                        canceled,
                                        handle,
                                    };
                                    if let Ok((_handle, session)) =
                                        server::start_stream(config, socket, handler).await
                                    {
                                        let _ = session.await;
                                    }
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
                fingerprint,
                cancel,
                forwarded,
                canceled,
                handle,
            }
        }

        fn config(&self) -> SshConfig {
            SshConfig::new(
                SshEndpoint::new("127.0.0.1", self.address.port(), "ops").expect("endpoint"),
                SshAuth::password("remote-forward-password"),
                HostKeyPolicy::pinned_sha256(self.fingerprint.clone()).expect("pin"),
            )
            .expect("config")
            .with_timeouts(SshTimeouts {
                connect: Duration::from_secs(5),
                handshake: Duration::from_secs(5),
                channel_open: Duration::from_secs(5),
                ..SshTimeouts::default()
            })
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn remote_forward_validates_loopback_targets_and_relays_data() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let echo_listener = TcpListener::bind("127.0.0.1:0").await.expect("echo bind");
        let echo_addr = echo_listener.local_addr().expect("echo addr");
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = echo_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 1024];
                    while let Ok(read) = stream.read(&mut buffer).await {
                        if read == 0 {
                            break;
                        }
                        if stream.write_all(&buffer[..read]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        let server = RemoteForwardTestServer::start(45_000, rand::rng()).await;
        let connection = SshConnection::connect(&server.config(), CancellationToken::new())
            .await
            .expect("connect mock ssh");
        let target = TcpTarget::new("127.0.0.1", echo_addr.port()).expect("target");

        let error = connection
            .open_remote_forward("0.0.0.0", 0, target.clone(), CancellationToken::new())
            .await
            .expect_err("non-loopback bind must fail");
        assert!(matches!(error, TransportError::Ssh(_)));
        let remote_target = TcpTarget::new("192.0.2.10", 80).expect("remote target");
        let error = connection
            .open_remote_forward("127.0.0.1", 0, remote_target, CancellationToken::new())
            .await
            .expect_err("non-loopback target must fail");
        assert!(matches!(error, TransportError::Ssh(_)));
        assert!(server.forwarded.lock().expect("forwarded").is_empty());

        let forward = connection
            .open_remote_forward("localhost", 0, target, CancellationToken::new())
            .await
            .expect("open remote forward");
        assert_eq!(forward.info().bind_host, "127.0.0.1");
        assert_eq!(forward.info().bind_port, 45_000);
        assert_eq!(
            server.forwarded.lock().expect("forwarded").as_slice(),
            &[("127.0.0.1".to_owned(), 45_000)]
        );
        let debug = format!("{forward:?}");
        assert!(debug.contains("RemoteForward"));
        assert!(debug.contains("45000"));
        let server_handle = server
            .handle
            .lock()
            .expect("server handle")
            .clone()
            .expect("forwarding handle");
        let channel = server_handle
            .channel_open_forwarded_tcpip("127.0.0.1", 45_000, "127.0.0.1", 54_321)
            .await
            .expect("open forwarded channel");
        let mut stream = channel.into_stream();
        stream.write_all(b"ping-over-forward").await.expect("write");
        let mut echoed = vec![0_u8; 17];
        stream.read_exact(&mut echoed).await.expect("read echo");
        assert_eq!(&echoed, b"ping-over-forward");
        drop(stream);

        forward.close().await.expect("close remote forward");
        assert!(forward.is_closed());
        assert_eq!(
            server.canceled.lock().expect("canceled").as_slice(),
            &[("127.0.0.1".to_owned(), 45_000)]
        );
        forward.close().await.expect("idempotent close");

        let rejected = server_handle
            .channel_open_forwarded_tcpip("127.0.0.1", 45_000, "127.0.0.1", 54_322)
            .await;
        assert!(rejected.is_err(), "route must be removed after close");
        connection.close().await.expect("close connection");
    }
}

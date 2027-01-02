use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use thiserror::Error;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_util::sync::CancellationToken;
use zeroize::{Zeroize, Zeroizing};

use crate::connector::{DirectTcpIpConnector, TunnelStream};
use crate::error::TransportError;
use crate::ssh::SecretText;
use crate::target::TcpTarget;

const SOCKS_VERSION: u8 = 0x05;
const SOCKS_AUTH_VERSION: u8 = 0x01;
const METHOD_NO_AUTH: u8 = 0x00;
const METHOD_USER_PASSWORD: u8 = 0x02;
const METHOD_NO_ACCEPTABLE: u8 = 0xff;
const CMD_CONNECT: u8 = 0x01;
const ATYP_IPV4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_IPV6: u8 = 0x04;
const REPLY_SUCCEEDED: u8 = 0x00;
const REPLY_GENERAL_FAILURE: u8 = 0x01;
const REPLY_CONNECTION_REFUSED: u8 = 0x05;
const REPLY_TTL_EXPIRED: u8 = 0x06;
const REPLY_COMMAND_NOT_SUPPORTED: u8 = 0x07;
const REPLY_ADDRESS_TYPE_NOT_SUPPORTED: u8 = 0x08;

const MAX_USERNAME_BYTES: usize = 255;
const MAX_PASSWORD_BYTES: usize = 255;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_HTTP_HEADERS: usize = 128;
const MAX_AUTHORITY_BYTES: usize = 512;
const MAX_CONNECTIONS_LIMIT: usize = 4_096;
const MAX_TIMEOUT: Duration = Duration::from_secs(3_600);
const GRACEFUL_TASK_WAIT: Duration = Duration::from_millis(100);

#[derive(Debug, Error)]
pub enum LocalProxyError {
    #[error("invalid local proxy configuration: {0}")]
    InvalidConfig(String),
    #[error("failed to bind local proxy: {0}")]
    Bind(String),
}

#[derive(Clone)]
pub struct LocalProxyConfig {
    pub bind_addr: SocketAddr,
    pub username: Option<String>,
    password: Option<SecretText>,
    pub max_connections: usize,
    pub handshake_timeout: Duration,
    pub connect_timeout: Duration,
}

impl Default for LocalProxyConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            username: None,
            password: None,
            max_connections: 128,
            handshake_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(20),
        }
    }
}

impl fmt::Debug for LocalProxyConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalProxyConfig")
            .field("bind_addr", &self.bind_addr)
            .field("username", &self.username.as_ref().map(|_| "[REDACTED]"))
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("max_connections", &self.max_connections)
            .field("handshake_timeout", &self.handshake_timeout)
            .field("connect_timeout", &self.connect_timeout)
            .finish()
    }
}

impl LocalProxyConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_bind_addr(mut self, bind_addr: SocketAddr) -> Self {
        self.bind_addr = bind_addr;
        self
    }

    pub fn with_auth(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.username = Some(username.into());
        self.password = Some(SecretText::new(password));
        self
    }

    pub fn without_auth(mut self) -> Self {
        self.username = None;
        self.password = None;
        self
    }

    pub fn has_auth(&self) -> bool {
        self.username.is_some()
    }

    pub fn validate(&self) -> Result<(), LocalProxyError> {
        if self.bind_addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
            return Err(invalid_config(
                "local proxy must bind exclusively to 127.0.0.1",
            ));
        }
        if !(1..=MAX_CONNECTIONS_LIMIT).contains(&self.max_connections) {
            return Err(invalid_config(format!(
                "max_connections must be between 1 and {MAX_CONNECTIONS_LIMIT}"
            )));
        }
        validate_timeout(self.handshake_timeout, "handshake_timeout")?;
        validate_timeout(self.connect_timeout, "connect_timeout")?;
        match (&self.username, &self.password) {
            (None, None) => Ok(()),
            (Some(_), None) | (None, Some(_)) => Err(invalid_config(
                "username and password must be configured together",
            )),
            (Some(username), Some(password)) => validate_credentials(username, password),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LocalProxyStats {
    pub active_connections: usize,
    pub total_connections: u64,
    pub rejected_connections: u64,
    pub completed_connections: u64,
    pub socks_connections: u64,
    pub http_connections: u64,
    pub auth_failures: u64,
    pub forwarded_connections: u64,
}

#[derive(Default)]
struct ProxyMetrics {
    active_connections: AtomicUsize,
    total_connections: AtomicU64,
    rejected_connections: AtomicU64,
    completed_connections: AtomicU64,
    socks_connections: AtomicU64,
    http_connections: AtomicU64,
    auth_failures: AtomicU64,
    forwarded_connections: AtomicU64,
}

impl ProxyMetrics {
    fn snapshot(&self) -> LocalProxyStats {
        LocalProxyStats {
            active_connections: self.active_connections.load(Ordering::Relaxed),
            total_connections: self.total_connections.load(Ordering::Relaxed),
            rejected_connections: self.rejected_connections.load(Ordering::Relaxed),
            completed_connections: self.completed_connections.load(Ordering::Relaxed),
            socks_connections: self.socks_connections.load(Ordering::Relaxed),
            http_connections: self.http_connections.load(Ordering::Relaxed),
            auth_failures: self.auth_failures.load(Ordering::Relaxed),
            forwarded_connections: self.forwarded_connections.load(Ordering::Relaxed),
        }
    }
}

struct ActiveConnectionGuard {
    _permit: tokio::sync::OwnedSemaphorePermit,
    metrics: Arc<ProxyMetrics>,
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        self.metrics
            .active_connections
            .fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct LocalProxyServer {
    local_addr: SocketAddr,
    cancel: CancellationToken,
    task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    metrics: Arc<ProxyMetrics>,
}

impl fmt::Debug for LocalProxyServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalProxyServer")
            .field("local_addr", &self.local_addr)
            .field("closed", &self.is_closed())
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl LocalProxyServer {
    pub async fn start(
        connector: Arc<dyn DirectTcpIpConnector>,
        config: LocalProxyConfig,
    ) -> Result<Arc<Self>, LocalProxyError> {
        Self::start_with_cancel(connector, config, CancellationToken::new()).await
    }

    pub async fn start_with_cancel(
        connector: Arc<dyn DirectTcpIpConnector>,
        config: LocalProxyConfig,
        cancellation: CancellationToken,
    ) -> Result<Arc<Self>, LocalProxyError> {
        config.validate()?;
        if cancellation.is_cancelled() {
            return Err(invalid_config("cancellation token is already cancelled"));
        }
        let listener = TcpListener::bind(config.bind_addr)
            .await
            .map_err(|error| LocalProxyError::Bind(error.to_string()))?;
        let local_addr = listener
            .local_addr()
            .map_err(|error| LocalProxyError::Bind(error.to_string()))?;
        if local_addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
            return Err(LocalProxyError::Bind(
                "bound address is not 127.0.0.1".to_owned(),
            ));
        }
        let cancel = cancellation.child_token();
        let metrics = Arc::new(ProxyMetrics::default());
        let server = Arc::new(Self {
            local_addr,
            cancel: cancel.clone(),
            task: tokio::sync::Mutex::new(None),
            metrics: Arc::clone(&metrics),
        });
        let task = tokio::spawn(run_accept_loop(
            listener, connector, config, cancel, metrics,
        ));
        *server.task.lock().await = Some(task);
        Ok(server)
    }

    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub const fn port(&self) -> u16 {
        self.local_addr.port()
    }

    pub fn stats(&self) -> LocalProxyStats {
        self.metrics.snapshot()
    }

    pub fn is_closed(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub async fn close(&self) {
        self.cancel.cancel();
        let mut task = self.task.lock().await;
        if let Some(handle) = task.take() {
            let _ = handle.await;
        }
    }
}

impl Drop for LocalProxyServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn run_accept_loop(
    listener: TcpListener,
    connector: Arc<dyn DirectTcpIpConnector>,
    config: LocalProxyConfig,
    cancel: CancellationToken,
    metrics: Arc<ProxyMetrics>,
) {
    let permits = Arc::new(Semaphore::new(config.max_connections));
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                if let Err(error) = result {
                    tracing::debug!(%error, "local proxy connection task ended unexpectedly");
                }
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    metrics.total_connections.fetch_add(1, Ordering::Relaxed);
                    let Ok(permit) = permits.clone().try_acquire_owned() else {
                        metrics.rejected_connections.fetch_add(1, Ordering::Relaxed);
                        drop(stream);
                        continue;
                    };
                    metrics.active_connections.fetch_add(1, Ordering::AcqRel);
                    let guard = ActiveConnectionGuard {
                        _permit: permit,
                        metrics: Arc::clone(&metrics),
                    };
                    let connector = Arc::clone(&connector);
                    let config = config.clone();
                    let connection_cancel = cancel.child_token();
                    let connection_metrics = Arc::clone(&metrics);
                    tasks.spawn(async move {
                        let _guard = guard;
                        let _ = handle_connection(
                            stream,
                            connector,
                            config,
                            connection_cancel,
                            connection_metrics.clone(),
                        )
                        .await;
                        connection_metrics
                            .completed_connections
                            .fetch_add(1, Ordering::Relaxed);
                    });
                }
                Err(error) => {
                    tracing::debug!(%error, "local proxy listener accept failed");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            },
        }
    }
    drop(listener);
    let graceful = async { while tasks.join_next().await.is_some() {} };
    if timeout(GRACEFUL_TASK_WAIT, graceful).await.is_err() {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }
}

async fn handle_connection(
    client: TcpStream,
    connector: Arc<dyn DirectTcpIpConnector>,
    config: LocalProxyConfig,
    cancel: CancellationToken,
    metrics: Arc<ProxyMetrics>,
) -> Result<(), TransportError> {
    let _ = client.set_nodelay(true);
    let deadline = Instant::now() + config.handshake_timeout;
    let mut first = [0_u8; 1];
    tokio::select! {
        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
        result = timeout_at(deadline, client.peek(&mut first)) => match result {
            Ok(Ok(0)) => return Err(TransportError::Closed),
            Ok(Ok(_)) => {}
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => return Err(TransportError::HandshakeTimeout),
        }
    }
    if first[0] == SOCKS_VERSION {
        metrics.socks_connections.fetch_add(1, Ordering::Relaxed);
        handle_socks5(client, connector, config, cancel, metrics, deadline).await
    } else {
        metrics.http_connections.fetch_add(1, Ordering::Relaxed);
        handle_http_connect(client, connector, config, cancel, metrics, deadline).await
    }
}

async fn handle_socks5(
    mut client: TcpStream,
    connector: Arc<dyn DirectTcpIpConnector>,
    config: LocalProxyConfig,
    cancel: CancellationToken,
    metrics: Arc<ProxyMetrics>,
    deadline: Instant,
) -> Result<(), TransportError> {
    let mut greeting = [0_u8; 2];
    read_exact_deadline(&mut client, &mut greeting, deadline, &cancel).await?;
    if greeting[0] != SOCKS_VERSION {
        return Err(TransportError::SocksProtocol(
            "SOCKS5 greeting version is invalid".to_owned(),
        ));
    }
    let method_count = usize::from(greeting[1]);
    if method_count == 0 {
        write_all_deadline(
            &mut client,
            &[SOCKS_VERSION, METHOD_NO_ACCEPTABLE],
            deadline,
            &cancel,
        )
        .await?;
        return Ok(());
    }
    let mut methods = vec![0_u8; method_count];
    read_exact_deadline(&mut client, &mut methods, deadline, &cancel).await?;
    let selected = if config.has_auth() {
        METHOD_USER_PASSWORD
    } else {
        METHOD_NO_AUTH
    };
    if !methods.contains(&selected) {
        write_all_deadline(
            &mut client,
            &[SOCKS_VERSION, METHOD_NO_ACCEPTABLE],
            deadline,
            &cancel,
        )
        .await?;
        return Ok(());
    }
    write_all_deadline(&mut client, &[SOCKS_VERSION, selected], deadline, &cancel).await?;
    if selected == METHOD_USER_PASSWORD
        && !authenticate_socks5(&mut client, &config, deadline, &cancel, &metrics).await?
    {
        return Ok(());
    }

    let mut header = [0_u8; 4];
    read_exact_deadline(&mut client, &mut header, deadline, &cancel).await?;
    if header[0] != SOCKS_VERSION {
        return Err(TransportError::SocksProtocol(
            "SOCKS5 request version is invalid".to_owned(),
        ));
    }
    let target = match read_socks_target(&mut client, header[3], deadline, &cancel).await {
        Ok(Some(target)) => target,
        Ok(None) => {
            write_all_deadline(
                &mut client,
                &socks_reply(REPLY_ADDRESS_TYPE_NOT_SUPPORTED),
                deadline,
                &cancel,
            )
            .await?;
            return Ok(());
        }
        Err(error) => {
            let _ = write_all_deadline(
                &mut client,
                &socks_reply(REPLY_GENERAL_FAILURE),
                deadline,
                &cancel,
            )
            .await;
            return Err(error);
        }
    };
    if header[1] != CMD_CONNECT {
        write_all_deadline(
            &mut client,
            &socks_reply(REPLY_COMMAND_NOT_SUPPORTED),
            deadline,
            &cancel,
        )
        .await?;
        return Ok(());
    }
    if header[2] != 0 {
        write_all_deadline(
            &mut client,
            &socks_reply(REPLY_GENERAL_FAILURE),
            deadline,
            &cancel,
        )
        .await?;
        return Ok(());
    }

    let remote = match connect_upstream(&connector, &target, &config, &cancel).await {
        Ok(remote) => remote,
        Err(UpstreamFailure::Cancelled) => return Err(TransportError::Cancelled),
        Err(UpstreamFailure::Timeout) => {
            let reply_deadline = Instant::now() + config.handshake_timeout;
            let _ = write_all_deadline(
                &mut client,
                &socks_reply(REPLY_TTL_EXPIRED),
                reply_deadline,
                &cancel,
            )
            .await;
            return Err(TransportError::ConnectTimeout);
        }
        Err(UpstreamFailure::Transport(error)) => {
            let reply = match error {
                TransportError::InvalidTarget => REPLY_ADDRESS_TYPE_NOT_SUPPORTED,
                _ => REPLY_CONNECTION_REFUSED,
            };
            let reply_deadline = Instant::now() + config.handshake_timeout;
            let _ =
                write_all_deadline(&mut client, &socks_reply(reply), reply_deadline, &cancel).await;
            return Err(error);
        }
    };
    metrics
        .forwarded_connections
        .fetch_add(1, Ordering::Relaxed);
    let reply_deadline = Instant::now() + config.handshake_timeout;
    write_all_deadline(
        &mut client,
        &socks_reply(REPLY_SUCCEEDED),
        reply_deadline,
        &cancel,
    )
    .await?;
    relay(client, remote, cancel).await
}

async fn authenticate_socks5(
    client: &mut TcpStream,
    config: &LocalProxyConfig,
    deadline: Instant,
    cancel: &CancellationToken,
    metrics: &ProxyMetrics,
) -> Result<bool, TransportError> {
    let mut prefix = [0_u8; 2];
    read_exact_deadline(client, &mut prefix, deadline, cancel).await?;
    if prefix[0] != SOCKS_AUTH_VERSION || prefix[1] == 0 {
        metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
        let _ = write_all_deadline(client, &[SOCKS_AUTH_VERSION, 0x01], deadline, cancel).await;
        return Ok(false);
    }
    let mut username = Zeroizing::new(vec![0_u8; usize::from(prefix[1])]);
    read_exact_deadline(client, username.as_mut_slice(), deadline, cancel).await?;
    let mut length = [0_u8; 1];
    read_exact_deadline(client, &mut length, deadline, cancel).await?;
    if length[0] == 0 {
        metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
        let _ = write_all_deadline(client, &[SOCKS_AUTH_VERSION, 0x01], deadline, cancel).await;
        return Ok(false);
    }
    let mut password = Zeroizing::new(vec![0_u8; usize::from(length[0])]);
    read_exact_deadline(client, password.as_mut_slice(), deadline, cancel).await?;
    let expected_username = config
        .username
        .as_deref()
        .map(str::as_bytes)
        .unwrap_or_default();
    let expected_password = config
        .password
        .as_ref()
        .map(SecretText::expose)
        .map(str::as_bytes)
        .unwrap_or_default();
    let valid = constant_time_eq(&username, expected_username)
        && constant_time_eq(&password, expected_password);
    if !valid {
        metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
        let _ = write_all_deadline(client, &[SOCKS_AUTH_VERSION, 0x01], deadline, cancel).await;
        return Ok(false);
    }
    write_all_deadline(client, &[SOCKS_AUTH_VERSION, 0x00], deadline, cancel).await?;
    Ok(true)
}

async fn read_socks_target(
    client: &mut TcpStream,
    address_type: u8,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Option<TcpTarget>, TransportError> {
    let host = match address_type {
        ATYP_IPV4 => {
            let mut octets = [0_u8; 4];
            read_exact_deadline(client, &mut octets, deadline, cancel).await?;
            std::net::Ipv4Addr::from(octets).to_string().into_bytes()
        }
        ATYP_IPV6 => {
            let mut octets = [0_u8; 16];
            read_exact_deadline(client, &mut octets, deadline, cancel).await?;
            std::net::Ipv6Addr::from(octets).to_string().into_bytes()
        }
        ATYP_DOMAIN => {
            let mut length = [0_u8; 1];
            read_exact_deadline(client, &mut length, deadline, cancel).await?;
            if length[0] == 0 {
                let mut port = [0_u8; 2];
                read_exact_deadline(client, &mut port, deadline, cancel).await?;
                return Err(TransportError::InvalidTarget);
            }
            let mut host = vec![0_u8; usize::from(length[0])];
            read_exact_deadline(client, &mut host, deadline, cancel).await?;
            host
        }
        _ => return Ok(None),
    };
    let mut port = [0_u8; 2];
    read_exact_deadline(client, &mut port, deadline, cancel).await?;
    let host = String::from_utf8(host).map_err(|_| TransportError::InvalidTarget)?;
    let target = TcpTarget::new(&host, u16::from_be_bytes(port))?;
    Ok(Some(target))
}

fn socks_reply(code: u8) -> [u8; 10] {
    [SOCKS_VERSION, code, 0x00, ATYP_IPV4, 0, 0, 0, 0, 0, 0]
}

async fn handle_http_connect(
    mut client: TcpStream,
    connector: Arc<dyn DirectTcpIpConnector>,
    config: LocalProxyConfig,
    cancel: CancellationToken,
    metrics: Arc<ProxyMetrics>,
    deadline: Instant,
) -> Result<(), TransportError> {
    let (mut headers, tail) = match read_http_headers(&mut client, deadline, &cancel).await {
        Ok(result) => result,
        Err(HttpReadFailure::TooLarge) => {
            let _ = write_http_failure(
                &mut client,
                "431 Request Header Fields Too Large",
                None,
                &cancel,
            )
            .await;
            return Err(TransportError::SocksProtocol(
                "HTTP CONNECT headers exceed limit".to_owned(),
            ));
        }
        Err(HttpReadFailure::Cancelled) => return Err(TransportError::Cancelled),
        Err(HttpReadFailure::Timeout) => return Err(TransportError::HandshakeTimeout),
        Err(HttpReadFailure::Io(error)) => return Err(error.into()),
    };
    let parsed = parse_http_connect_request(&headers);
    headers.zeroize();
    let request = match parsed {
        Ok(request) => request,
        Err(failure) => {
            let _ = write_http_failure(
                &mut client,
                failure.status(),
                failure.extra_header(),
                &cancel,
            )
            .await;
            return Err(TransportError::SocksProtocol(format!(
                "HTTP CONNECT request rejected: {}",
                failure.status()
            )));
        }
    };
    if config.has_auth()
        && !http_authorization_valid(
            &config,
            request.authorization.as_ref().map(SecretText::expose),
        )
    {
        metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
        let _ = write_http_failure(
            &mut client,
            "407 Proxy Authentication Required",
            Some("Proxy-Authenticate: Basic realm=\"OrbitDesk Proxy\"\r\n"),
            &cancel,
        )
        .await;
        return Ok(());
    }
    let remote = match connect_upstream(&connector, &request.target, &config, &cancel).await {
        Ok(remote) => remote,
        Err(UpstreamFailure::Cancelled) => return Err(TransportError::Cancelled),
        Err(UpstreamFailure::Timeout) => {
            let _ = write_http_failure(&mut client, "504 Gateway Timeout", None, &cancel).await;
            return Err(TransportError::ConnectTimeout);
        }
        Err(UpstreamFailure::Transport(error)) => {
            let _ = write_http_failure(&mut client, "502 Bad Gateway", None, &cancel).await;
            return Err(error);
        }
    };
    metrics
        .forwarded_connections
        .fetch_add(1, Ordering::Relaxed);
    write_http_response(&mut client, "200 Connection Established", None, &cancel).await?;
    if !tail.is_empty() {
        let mut remote = remote;
        tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(config.connect_timeout, remote.write_all(&tail)) => match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return Err(error.into()),
                Err(_) => return Err(TransportError::ConnectTimeout),
            }
        }
        relay(client, remote, cancel).await
    } else {
        relay(client, remote, cancel).await
    }
}

enum HttpReadFailure {
    TooLarge,
    Cancelled,
    Timeout,
    Io(std::io::Error),
}

async fn read_http_headers(
    client: &mut TcpStream,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, Vec<u8>), HttpReadFailure> {
    let mut buffer = Vec::with_capacity(1024);
    loop {
        if let Some(position) = find_bytes(&buffer, b"\r\n\r\n") {
            let tail = buffer.split_off(position + 4);
            if position + 4 > MAX_HTTP_HEADER_BYTES {
                return Err(HttpReadFailure::TooLarge);
            }
            buffer.truncate(position);
            return Ok((buffer, tail));
        }
        let mut chunk = [0_u8; 2048];
        let count = tokio::select! {
            _ = cancel.cancelled() => return Err(HttpReadFailure::Cancelled),
            result = timeout_at(deadline, client.read(&mut chunk)) => match result {
                Ok(Ok(count)) => count,
                Ok(Err(error)) => return Err(HttpReadFailure::Io(error)),
                Err(_) => return Err(HttpReadFailure::Timeout),
            }
        };
        if count == 0 {
            return Err(HttpReadFailure::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "client closed during HTTP CONNECT headers",
            )));
        }
        buffer.extend_from_slice(&chunk[..count]);
        if let Some(position) = find_bytes(&buffer, b"\r\n\r\n") {
            if position + 4 > MAX_HTTP_HEADER_BYTES {
                return Err(HttpReadFailure::TooLarge);
            }
            let tail = buffer.split_off(position + 4);
            buffer.truncate(position);
            return Ok((buffer, tail));
        }
        if buffer.len() > MAX_HTTP_HEADER_BYTES {
            return Err(HttpReadFailure::TooLarge);
        }
    }
}

struct HttpConnectRequest {
    target: TcpTarget,
    authorization: Option<SecretText>,
}

enum HttpRequestFailure {
    BadRequest,
    MethodNotAllowed,
}

impl HttpRequestFailure {
    fn status(&self) -> &'static str {
        match self {
            Self::BadRequest => "400 Bad Request",
            Self::MethodNotAllowed => "405 Method Not Allowed",
        }
    }

    fn extra_header(&self) -> Option<&'static str> {
        match self {
            Self::BadRequest => None,
            Self::MethodNotAllowed => Some("Allow: CONNECT\r\n"),
        }
    }
}

fn parse_http_connect_request(headers: &[u8]) -> Result<HttpConnectRequest, HttpRequestFailure> {
    if headers.is_empty()
        || headers.iter().any(|byte| {
            *byte == 0
                || (*byte < 0x20 && !matches!(*byte, b'\r' | b'\n' | b'\t'))
                || *byte == 0x7f
                || *byte >= 0x80
        })
    {
        return Err(HttpRequestFailure::BadRequest);
    }
    let text = std::str::from_utf8(headers).map_err(|_| HttpRequestFailure::BadRequest)?;
    let mut lines = text.split("\r\n");
    let request_line = lines.next().ok_or(HttpRequestFailure::BadRequest)?;
    if request_line.contains('\r') || request_line.contains('\n') {
        return Err(HttpRequestFailure::BadRequest);
    }
    let mut parts = request_line.split(' ');
    let method = parts.next().ok_or(HttpRequestFailure::BadRequest)?;
    let authority = parts.next().ok_or(HttpRequestFailure::BadRequest)?;
    let version = parts.next().ok_or(HttpRequestFailure::BadRequest)?;
    if method.is_empty() || authority.is_empty() || version.is_empty() || parts.next().is_some() {
        return Err(HttpRequestFailure::BadRequest);
    }
    if method != "CONNECT" {
        return Err(HttpRequestFailure::MethodNotAllowed);
    }
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(HttpRequestFailure::BadRequest);
    }
    let target = parse_http_authority(authority).ok_or(HttpRequestFailure::BadRequest)?;
    let mut authorization = None;
    let mut header_count = 0usize;
    let mut content_length_seen = false;
    let mut transfer_encoding_seen = false;
    for line in lines {
        if line.is_empty() {
            return Err(HttpRequestFailure::BadRequest);
        }
        header_count += 1;
        if header_count > MAX_HTTP_HEADERS
            || line.starts_with([' ', '\t'])
            || line.contains('\r')
            || line.contains('\n')
        {
            return Err(HttpRequestFailure::BadRequest);
        }
        let (name, value) = line.split_once(':').ok_or(HttpRequestFailure::BadRequest)?;
        if !valid_header_name(name.as_bytes()) {
            return Err(HttpRequestFailure::BadRequest);
        }
        let value = value.trim_matches([' ', '\t']);
        if value
            .bytes()
            .any(|byte| !(byte == b'\t' || (0x20..=0x7e).contains(&byte)))
        {
            return Err(HttpRequestFailure::BadRequest);
        }
        if name.eq_ignore_ascii_case("proxy-authorization") {
            if authorization.replace(SecretText::new(value)).is_some() {
                return Err(HttpRequestFailure::BadRequest);
            }
        } else if name.eq_ignore_ascii_case("content-length") {
            if content_length_seen || value != "0" {
                return Err(HttpRequestFailure::BadRequest);
            }
            content_length_seen = true;
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            transfer_encoding_seen = true;
        }
    }
    if transfer_encoding_seen {
        return Err(HttpRequestFailure::BadRequest);
    }
    Ok(HttpConnectRequest {
        target,
        authorization,
    })
}

fn parse_http_authority(authority: &str) -> Option<TcpTarget> {
    if authority.is_empty()
        || authority.len() > MAX_AUTHORITY_BYTES
        || authority
            .bytes()
            .any(|byte| byte <= 0x20 || byte == 0x7f || byte >= 0x80)
        || authority
            .bytes()
            .any(|byte| matches!(byte, b'@' | b'/' | b'?' | b'#' | b'\\'))
    {
        return None;
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, port) = rest.split_once("]:")?;
        (format!("[{host}]"), port)
    } else {
        let (host, port) = authority.rsplit_once(':')?;
        if host.is_empty() || host.contains(':') {
            return None;
        }
        (host.to_owned(), port)
    };
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|port| *port > 0)?;
    TcpTarget::new(&host, port).ok()
}

fn valid_header_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.iter().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    *byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn http_authorization_valid(config: &LocalProxyConfig, authorization: Option<&str>) -> bool {
    let Some(authorization) = authorization else {
        return false;
    };
    let mut parts = authorization.split_ascii_whitespace();
    let Some(scheme) = parts.next() else {
        return false;
    };
    let Some(token) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || !scheme.eq_ignore_ascii_case("basic") {
        return false;
    }
    let Some(decoded) = decode_base64(token) else {
        return false;
    };
    let decoded = Zeroizing::new(decoded);
    let Some(separator) = decoded.iter().position(|byte| *byte == b':') else {
        return false;
    };
    let username = &decoded[..separator];
    let password = &decoded[separator + 1..];
    let expected_username = config
        .username
        .as_deref()
        .map(str::as_bytes)
        .unwrap_or_default();
    let expected_password = config
        .password
        .as_ref()
        .map(SecretText::expose)
        .map(str::as_bytes)
        .unwrap_or_default();
    constant_time_eq(username, expected_username) && constant_time_eq(password, expected_password)
}

async fn write_http_failure(
    client: &mut TcpStream,
    status: &'static str,
    extra_header: Option<&'static str>,
    cancel: &CancellationToken,
) -> Result<(), TransportError> {
    write_http_response(client, status, extra_header, cancel).await
}

async fn write_http_response(
    client: &mut TcpStream,
    status: &'static str,
    extra_header: Option<&'static str>,
    cancel: &CancellationToken,
) -> Result<(), TransportError> {
    let mut response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\nProxy-Agent: OrbitDesk\r\n"
    );
    if let Some(extra) = extra_header {
        response.push_str(extra);
    }
    response.push_str("\r\n");
    tokio::select! {
        _ = cancel.cancelled() => Err(TransportError::Cancelled),
        result = timeout(Duration::from_secs(5), client.write_all(response.as_bytes())) => match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(error.into()),
            Err(_) => Err(TransportError::HandshakeTimeout),
        }
    }
}

enum UpstreamFailure {
    Cancelled,
    Timeout,
    Transport(TransportError),
}

async fn connect_upstream(
    connector: &Arc<dyn DirectTcpIpConnector>,
    target: &TcpTarget,
    config: &LocalProxyConfig,
    cancel: &CancellationToken,
) -> Result<Box<dyn TunnelStream>, UpstreamFailure> {
    tokio::select! {
        _ = cancel.cancelled() => Err(UpstreamFailure::Cancelled),
        result = timeout(
            config.connect_timeout,
            connector.open_tcpip(target, cancel.child_token()),
        ) => match result {
            Ok(Ok(remote)) => Ok(remote),
            Ok(Err(error)) => Err(UpstreamFailure::Transport(error)),
            Err(_) => Err(UpstreamFailure::Timeout),
        }
    }
}

async fn relay(
    mut client: TcpStream,
    mut remote: Box<dyn TunnelStream>,
    cancel: CancellationToken,
) -> Result<(), TransportError> {
    tokio::select! {
        _ = cancel.cancelled() => Ok(()),
        result = copy_bidirectional(&mut client, &mut remote) => match result {
            Ok(_) => Ok(()),
            Err(error) if is_normal_disconnect(&error) => Ok(()),
            Err(error) => Err(TransportError::from(error)),
        }
    }
}

async fn read_exact_deadline(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), TransportError> {
    tokio::select! {
        _ = cancel.cancelled() => Err(TransportError::Cancelled),
        result = timeout_at(deadline, stream.read_exact(buffer)) => match result {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) => Err(error.into()),
            Err(_) => Err(TransportError::HandshakeTimeout),
        }
    }
}

async fn write_all_deadline(
    stream: &mut TcpStream,
    bytes: &[u8],
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), TransportError> {
    tokio::select! {
        _ = cancel.cancelled() => Err(TransportError::Cancelled),
        result = timeout_at(deadline, stream.write_all(bytes)) => match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(error.into()),
            Err(_) => Err(TransportError::HandshakeTimeout),
        }
    }
}

fn validate_timeout(timeout: Duration, name: &str) -> Result<(), LocalProxyError> {
    if timeout.is_zero() || timeout > MAX_TIMEOUT {
        return Err(invalid_config(format!(
            "{name} must be greater than zero and at most {} seconds",
            MAX_TIMEOUT.as_secs()
        )));
    }
    Ok(())
}

fn validate_credentials(username: &str, password: &SecretText) -> Result<(), LocalProxyError> {
    if username.is_empty()
        || username.len() > MAX_USERNAME_BYTES
        || username.contains(':')
        || username.chars().any(char::is_control)
    {
        return Err(invalid_config(
            "proxy username must be 1-255 bytes without ':' or control characters",
        ));
    }
    let password = password.expose();
    if password.is_empty()
        || password.len() > MAX_PASSWORD_BYTES
        || password.chars().any(char::is_control)
    {
        return Err(invalid_config(
            "proxy password must be 1-255 bytes without control characters",
        ));
    }
    Ok(())
}

fn invalid_config(message: impl Into<String>) -> LocalProxyError {
    LocalProxyError::InvalidConfig(message.into())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let max_len = left.len().max(right.len());
    let mut difference = left.len() ^ right.len();
    for index in 0..max_len {
        let left_byte = left.get(index).copied().unwrap_or(0);
        let right_byte = right.get(index).copied().unwrap_or(0);
        difference |= usize::from(left_byte ^ right_byte);
    }
    difference == 0
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    if input.is_empty() || input.len() % 4 != 0 {
        return None;
    }
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(input.len() / 4 * 3);
    let (chunks, _) = bytes.as_chunks::<4>();
    for (chunk_index, chunk) in chunks.iter().enumerate() {
        let last_chunk = chunk_index + 1 == chunks.len();
        let first = base64_value(chunk[0])?;
        let second = base64_value(chunk[1])?;
        if chunk[2] == b'=' {
            if !last_chunk || chunk[3] != b'=' || second & 0x0f != 0 {
                return None;
            }
            output.push((first << 2) | (second >> 4));
            continue;
        }
        let third = base64_value(chunk[2])?;
        if chunk[3] == b'=' {
            if !last_chunk || third & 0x03 != 0 {
                return None;
            }
            output.push((first << 2) | (second >> 4));
            output.push((second << 4) | (third >> 2));
            continue;
        }
        let fourth = base64_value(chunk[3])?;
        output.push((first << 2) | (second >> 4));
        output.push((second << 4) | (third >> 2));
        output.push((third << 6) | fourth);
    }
    Some(output)
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn is_normal_disconnect(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::NotConnected
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;

    struct LocalConnector {
        targets: Mutex<Vec<String>>,
        delay: Duration,
        calls: AtomicUsize,
    }

    impl LocalConnector {
        fn new() -> Self {
            Self {
                targets: Mutex::new(Vec::new()),
                delay: Duration::ZERO,
                calls: AtomicUsize::new(0),
            }
        }

        fn delayed(delay: Duration) -> Self {
            Self {
                targets: Mutex::new(Vec::new()),
                delay,
                calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl DirectTcpIpConnector for LocalConnector {
        async fn open_tcpip(
            &self,
            target: &TcpTarget,
            cancel: CancellationToken,
        ) -> Result<Box<dyn TunnelStream>, TransportError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.targets
                .lock()
                .expect("targets")
                .push(target.authority());
            if !self.delay.is_zero() {
                tokio::select! {
                    _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                    _ = tokio::time::sleep(self.delay) => {}
                }
            }
            let stream = TcpStream::connect((target.host(), target.port())).await?;
            Ok(Box::new(stream))
        }

        async fn is_closed(&self) -> bool {
            false
        }

        async fn close(&self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    async fn start_echo() -> (SocketAddr, CancellationToken) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind echo");
        let address = listener.local_addr().expect("echo addr");
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break };
                        tokio::spawn(async move {
                            let (mut reader, mut writer) = stream.split();
                            let _ = tokio::io::copy(&mut reader, &mut writer).await;
                        });
                    }
                }
            }
        });
        (address, cancel)
    }

    async fn echo_roundtrip(stream: &mut TcpStream, payload: &[u8]) {
        stream.write_all(payload).await.expect("write payload");
        let mut echoed = vec![0_u8; payload.len()];
        tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut echoed))
            .await
            .expect("echo timeout")
            .expect("read echo");
        assert_eq!(echoed, payload);
    }

    async fn socks_connect(
        proxy: &LocalProxyServer,
        target: TcpTarget,
        auth: Option<(&str, &str)>,
    ) -> TcpStream {
        let mut stream = TcpStream::connect(proxy.local_addr())
            .await
            .expect("connect");
        let methods: &[u8] = if auth.is_some() { &[2] } else { &[0] };
        let mut greeting = vec![5, methods.len() as u8];
        greeting.extend_from_slice(methods);
        stream.write_all(&greeting).await.expect("greeting");
        let mut selected = [0_u8; 2];
        stream.read_exact(&mut selected).await.expect("select");
        assert_eq!(selected[0], 5);
        if let Some((username, password)) = auth {
            assert_eq!(selected[1], 2);
            let mut auth_bytes = vec![1, username.len() as u8];
            auth_bytes.extend_from_slice(username.as_bytes());
            auth_bytes.push(password.len() as u8);
            auth_bytes.extend_from_slice(password.as_bytes());
            stream.write_all(&auth_bytes).await.expect("auth");
            let mut response = [0_u8; 2];
            stream
                .read_exact(&mut response)
                .await
                .expect("auth response");
            assert_eq!(response, [1, 0]);
        } else {
            assert_eq!(selected[1], 0);
        }
        let mut request = vec![5, 1, 0];
        let host = target.host();
        if let Ok(address) = host.parse::<std::net::Ipv4Addr>() {
            request.push(ATYP_IPV4);
            request.extend_from_slice(&address.octets());
        } else if let Ok(address) = host.parse::<std::net::Ipv6Addr>() {
            request.push(ATYP_IPV6);
            request.extend_from_slice(&address.octets());
        } else {
            request.push(ATYP_DOMAIN);
            request.push(host.len() as u8);
            request.extend_from_slice(host.as_bytes());
        }
        request.extend_from_slice(&target.port().to_be_bytes());
        stream.write_all(&request).await.expect("request");
        let mut reply = [0_u8; 10];
        stream.read_exact(&mut reply).await.expect("reply");
        assert_eq!(reply[1], 0, "SOCKS reply failed: {reply:?}");
        stream
    }

    async fn read_http_status(stream: &mut TcpStream) -> String {
        let mut response = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let count = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut chunk))
                .await
                .expect("status timeout")
                .expect("status read");
            assert!(count > 0, "connection closed before HTTP response");
            response.extend_from_slice(&chunk[..count]);
            if find_bytes(&response, b"\r\n\r\n").is_some() {
                break;
            }
        }
        String::from_utf8_lossy(&response)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    #[tokio::test]
    async fn socks5_forwards_domain_ipv4_and_ipv6_without_auth() {
        let (echo_address, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector::new());
        let server = LocalProxyServer::start(connector.clone(), LocalProxyConfig::default())
            .await
            .expect("start proxy");
        assert_eq!(server.local_addr().ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));

        for host in ["127.0.0.1", "localhost"] {
            let target = TcpTarget::new(host, echo_address.port()).expect("target");
            let mut stream = socks_connect(&server, target, None).await;
            echo_roundtrip(&mut stream, b"socks5-ok").await;
        }

        if let Ok(listener) = TcpListener::bind("[::1]:0").await {
            let address = listener.local_addr().expect("ipv6 echo addr");
            let token = CancellationToken::new();
            let shutdown = token.clone();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        accepted = listener.accept() => {
                            let Ok((mut stream, _)) = accepted else { break };
                            tokio::spawn(async move {
                                let (mut reader, mut writer) = stream.split();
                                let _ = tokio::io::copy(&mut reader, &mut writer).await;
                            });
                        }
                    }
                }
            });
            let target = TcpTarget::new("::1", address.port()).expect("ipv6 target");
            let mut stream = socks_connect(&server, target, None).await;
            echo_roundtrip(&mut stream, b"socks5-ipv6").await;
            token.cancel();
        }

        let targets = connector.targets.lock().expect("targets").clone();
        assert!(
            targets
                .iter()
                .any(|target| target.starts_with("127.0.0.1:"))
        );
        assert!(
            targets
                .iter()
                .any(|target| target.starts_with("localhost:"))
        );
        assert_eq!(server.stats().forwarded_connections, targets.len() as u64);
        server.close().await;
        assert!(server.is_closed());
        echo_cancel.cancel();
    }

    #[tokio::test]
    async fn socks5_user_password_auth_succeeds_and_rejects_bad_credentials() {
        let (echo_address, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector::new());
        let server = LocalProxyServer::start(
            connector,
            LocalProxyConfig::default().with_auth("alice", "s3cret"),
        )
        .await
        .expect("start proxy");

        let target = TcpTarget::new("127.0.0.1", echo_address.port()).expect("target");
        let mut stream = socks_connect(&server, target.clone(), Some(("alice", "s3cret"))).await;
        echo_roundtrip(&mut stream, b"auth-ok").await;
        drop(stream);

        let mut rejected = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        rejected.write_all(&[5, 1, 2]).await.expect("greeting");
        let mut method = [0_u8; 2];
        rejected.read_exact(&mut method).await.expect("method");
        assert_eq!(method, [5, 2]);
        let mut wrong = vec![1, 5];
        wrong.extend_from_slice(b"alice");
        wrong.push(5);
        wrong.extend_from_slice(b"wrong");
        rejected.write_all(&wrong).await.expect("wrong auth");
        let mut response = [0_u8; 2];
        rejected
            .read_exact(&mut response)
            .await
            .expect("auth response");
        assert_eq!(response, [1, 1]);
        assert_eq!(server.stats().auth_failures, 1);

        let mut no_auth_only = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        no_auth_only.write_all(&[5, 1, 0]).await.expect("greeting");
        let mut method = [0_u8; 2];
        no_auth_only.read_exact(&mut method).await.expect("method");
        assert_eq!(method, [5, 0xff]);

        server.close().await;
        echo_cancel.cancel();
    }

    #[tokio::test]
    async fn http_connect_supports_basic_auth_tail_bytes_and_strict_errors() {
        let (echo_address, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector::new());
        let server = LocalProxyServer::start(
            connector,
            LocalProxyConfig::default().with_auth("alice", "s3cret"),
        )
        .await
        .expect("start proxy");

        let target = format!("127.0.0.1:{}", echo_address.port());
        let basic = encode_base64("alice:s3cret");

        let mut missing = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        missing
            .write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes())
            .await
            .expect("missing auth request");
        assert_eq!(
            read_http_status(&mut missing).await,
            "HTTP/1.1 407 Proxy Authentication Required"
        );
        assert_eq!(server.stats().auth_failures, 1);

        let mut wrong = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        let bad = encode_base64("alice:wrong");
        wrong
            .write_all(
                format!("CONNECT {target} HTTP/1.1\r\nProxy-Authorization: Basic {bad}\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .expect("wrong auth request");
        assert_eq!(
            read_http_status(&mut wrong).await,
            "HTTP/1.1 407 Proxy Authentication Required"
        );
        assert_eq!(server.stats().auth_failures, 2);

        let mut success = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        let request = format!(
            "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: Basic {basic}\r\n\r\nTAIL-DATA"
        );
        success
            .write_all(request.as_bytes())
            .await
            .expect("good auth request");
        let response = read_http_status(&mut success).await;
        assert_eq!(response, "HTTP/1.1 200 Connection Established");
        let mut echoed = [0_u8; 9];
        tokio::time::timeout(Duration::from_secs(3), success.read_exact(&mut echoed))
            .await
            .expect("tail echo timeout")
            .expect("tail echo");
        assert_eq!(echoed.as_slice(), b"TAIL-DATA");
        echo_roundtrip(&mut success, b"after-connect").await;

        let mut injected = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        injected
            .write_all(
                format!(
                    "CONNECT {target} HTTP/1.1\r\nProxy-Authorization: Basic {basic}\r\nBadHeader\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .expect("injected request");
        assert_eq!(
            read_http_status(&mut injected).await,
            "HTTP/1.1 400 Bad Request"
        );

        let mut non_connect = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        non_connect
            .write_all(b"GET / HTTP/1.1\r\nHost: example\r\n\r\n")
            .await
            .expect("GET request");
        assert_eq!(
            read_http_status(&mut non_connect).await,
            "HTTP/1.1 405 Method Not Allowed"
        );

        for authority in [
            "user@127.0.0.1:80",
            "127.0.0.1:0",
            "127.0.0.1:99999",
            "bad host:80",
            "2001:db8::1:443",
        ] {
            let mut invalid = TcpStream::connect(server.local_addr())
                .await
                .expect("connect");
            invalid
                .write_all(
                    format!(
                        "CONNECT {authority} HTTP/1.1\r\nProxy-Authorization: Basic {basic}\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await
                .expect("invalid target");
            assert_eq!(
                read_http_status(&mut invalid).await,
                "HTTP/1.1 400 Bad Request"
            );
        }

        server.close().await;
        echo_cancel.cancel();
    }

    #[tokio::test]
    async fn enforces_connection_limits_request_size_handshake_and_connect_timeouts() {
        let (echo_address, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector::new());
        let config = LocalProxyConfig {
            max_connections: 1,
            handshake_timeout: Duration::from_millis(180),
            connect_timeout: Duration::from_millis(180),
            ..LocalProxyConfig::default()
        };
        let server = LocalProxyServer::start(connector.clone(), config)
            .await
            .expect("start proxy");

        let target = format!("127.0.0.1:{}", echo_address.port());
        let mut first = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        first
            .write_all(format!("CONNECT {target} HTTP/1.0\r\n\r\n").as_bytes())
            .await
            .expect("first request");
        assert_eq!(
            read_http_status(&mut first).await,
            "HTTP/1.1 200 Connection Established"
        );
        echo_roundtrip(&mut first, b"held").await;

        let mut second = TcpStream::connect(server.local_addr())
            .await
            .expect("second connect");
        let mut byte = [0_u8; 1];
        let count = tokio::time::timeout(Duration::from_secs(2), second.read(&mut byte))
            .await
            .expect("second timeout");
        assert!(matches!(count, Ok(0) | Err(_)));
        let stats = server.stats();
        assert_eq!(stats.active_connections, 1);
        assert_eq!(stats.rejected_connections, 1);
        drop(first);
        wait_for_idle(&server).await;

        let mut oversized = TcpStream::connect(server.local_addr())
            .await
            .expect("oversized");
        let huge = format!(
            "CONNECT {target} HTTP/1.1\r\nX-Fill: {}\r\n",
            "a".repeat(MAX_HTTP_HEADER_BYTES + 16)
        );
        oversized
            .write_all(huge.as_bytes())
            .await
            .expect("huge write");
        assert_eq!(
            read_http_status(&mut oversized).await,
            "HTTP/1.1 431 Request Header Fields Too Large"
        );
        wait_for_idle(&server).await;

        let mut slow = TcpStream::connect(server.local_addr()).await.expect("slow");
        slow.write_all(&[5, 1]).await.expect("partial greeting");
        let mut response = [0_u8; 2];
        let result = tokio::time::timeout(Duration::from_secs(2), slow.read(&mut response))
            .await
            .expect("handshake timeout outer");
        assert!(matches!(result, Ok(0) | Err(_)));
        wait_for_idle(&server).await;
        server.close().await;

        let delayed_connector = Arc::new(LocalConnector::delayed(Duration::from_secs(2)));
        let delayed_server = LocalProxyServer::start(
            delayed_connector,
            LocalProxyConfig {
                handshake_timeout: Duration::from_secs(1),
                connect_timeout: Duration::from_millis(150),
                ..LocalProxyConfig::default()
            },
        )
        .await
        .expect("delayed proxy");
        let mut timeout_client = TcpStream::connect(delayed_server.local_addr())
            .await
            .expect("connect");
        timeout_client
            .write_all(format!("CONNECT {target} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .expect("timeout request");
        assert_eq!(
            read_http_status(&mut timeout_client).await,
            "HTTP/1.1 504 Gateway Timeout"
        );
        wait_for_idle(&delayed_server).await;
        delayed_server.close().await;
        echo_cancel.cancel();
    }

    #[tokio::test]
    async fn socks5_rejects_unsupported_commands_and_malformed_requests() {
        let connector = Arc::new(LocalConnector::new());
        let server = LocalProxyServer::start(connector.clone(), LocalProxyConfig::default())
            .await
            .expect("start proxy");
        let mut method = [0_u8; 2];
        let mut reply = [0_u8; 10];

        let mut unsupported_command = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        unsupported_command
            .write_all(&[5, 1, 0])
            .await
            .expect("greeting");
        unsupported_command
            .read_exact(&mut method)
            .await
            .expect("method");
        assert_eq!(method, [5, 0]);
        unsupported_command
            .write_all(&[5, 2, 0, 1, 127, 0, 0, 1, 0, 22])
            .await
            .expect("bind request");
        unsupported_command
            .read_exact(&mut reply)
            .await
            .expect("bind reply");
        assert_eq!(reply[1], REPLY_COMMAND_NOT_SUPPORTED);

        let mut bad_address = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        bad_address.write_all(&[5, 1, 0]).await.expect("greeting");
        bad_address.read_exact(&mut method).await.expect("method");
        bad_address
            .write_all(&[5, 1, 0, 0x09])
            .await
            .expect("bad atyp");
        bad_address
            .read_exact(&mut reply)
            .await
            .expect("atyp reply");
        assert_eq!(reply[1], REPLY_ADDRESS_TYPE_NOT_SUPPORTED);

        let mut bad_rsv = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        bad_rsv.write_all(&[5, 1, 0]).await.expect("greeting");
        bad_rsv.read_exact(&mut method).await.expect("method");
        bad_rsv
            .write_all(&[5, 1, 1, 1, 127, 0, 0, 1, 0, 22])
            .await
            .expect("bad rsv");
        bad_rsv.read_exact(&mut reply).await.expect("rsv reply");
        assert_eq!(reply[1], REPLY_GENERAL_FAILURE);

        let mut bad_domain = TcpStream::connect(server.local_addr())
            .await
            .expect("connect");
        bad_domain.write_all(&[5, 1, 0]).await.expect("greeting");
        bad_domain.read_exact(&mut method).await.expect("method");
        bad_domain
            .write_all(&[5, 1, 0, 3, 3, b'a', b'/', b'b', 0, 80])
            .await
            .expect("bad domain");
        bad_domain
            .read_exact(&mut reply)
            .await
            .expect("domain reply");
        assert_eq!(reply[1], REPLY_GENERAL_FAILURE);
        assert_eq!(connector.calls.load(Ordering::SeqCst), 0);
        server.close().await;
    }

    #[tokio::test]
    async fn close_atomically_stops_active_tunnels_and_withdraws_listener() {
        let (echo_address, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector::new());
        let server = LocalProxyServer::start(connector, LocalProxyConfig::default())
            .await
            .expect("start proxy");
        let target = TcpTarget::new("127.0.0.1", echo_address.port()).expect("target");
        let mut tunnel = socks_connect(&server, target, None).await;
        echo_roundtrip(&mut tunnel, b"before-close").await;
        assert_eq!(server.stats().active_connections, 1);

        server.close().await;
        assert!(server.is_closed());
        assert_eq!(server.stats().active_connections, 0);
        assert!(
            TcpStream::connect(server.local_addr()).await.is_err(),
            "listener must stop accepting"
        );
        let mut byte = [0_u8; 1];
        let result = tokio::time::timeout(Duration::from_secs(2), tunnel.read(&mut byte))
            .await
            .expect("tunnel close timeout");
        assert!(matches!(result, Ok(0) | Err(_)));
        echo_cancel.cancel();
    }

    #[tokio::test]
    async fn external_cancellation_token_stops_server_and_active_tunnel() {
        let (echo_address, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector::new());
        let external = CancellationToken::new();
        let server = LocalProxyServer::start_with_cancel(
            connector,
            LocalProxyConfig::default(),
            external.clone(),
        )
        .await
        .expect("start proxy");
        let target = TcpTarget::new("127.0.0.1", echo_address.port()).expect("target");
        let mut tunnel = socks_connect(&server, target, None).await;
        echo_roundtrip(&mut tunnel, b"before-cancel").await;

        let pre_cancelled = CancellationToken::new();
        pre_cancelled.cancel();
        assert!(matches!(
            LocalProxyServer::start_with_cancel(
                Arc::new(LocalConnector::new()),
                LocalProxyConfig::default(),
                pre_cancelled,
            )
            .await,
            Err(LocalProxyError::InvalidConfig(_))
        ));

        external.cancel();
        wait_for_idle(&server).await;
        assert!(server.is_closed());
        let mut byte = [0_u8; 1];
        let result = tokio::time::timeout(Duration::from_secs(2), tunnel.read(&mut byte))
            .await
            .expect("tunnel cancel timeout");
        assert!(matches!(result, Ok(0) | Err(_)));
        assert!(TcpStream::connect(server.local_addr()).await.is_err());
        server.close().await;
        echo_cancel.cancel();
    }

    #[tokio::test]
    async fn closing_server_does_not_cancel_caller_token() {
        let external = CancellationToken::new();
        let server = LocalProxyServer::start_with_cancel(
            Arc::new(LocalConnector::new()),
            LocalProxyConfig::default(),
            external.clone(),
        )
        .await
        .expect("start proxy");
        server.close().await;
        assert!(server.is_closed());
        assert!(!external.is_cancelled());
    }

    #[tokio::test]
    async fn socks5_success_reply_uses_fresh_deadline_after_connect() {
        let (echo_address, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector::delayed(Duration::from_millis(400)));
        let server = LocalProxyServer::start(
            connector,
            LocalProxyConfig {
                handshake_timeout: Duration::from_millis(200),
                connect_timeout: Duration::from_secs(2),
                ..LocalProxyConfig::default()
            },
        )
        .await
        .expect("start proxy");
        let target = TcpTarget::new("127.0.0.1", echo_address.port()).expect("target");
        let mut stream = socks_connect(&server, target, None).await;
        echo_roundtrip(&mut stream, b"late-connect").await;
        server.close().await;
        echo_cancel.cancel();
    }

    #[test]
    fn validates_config_and_base64() {
        assert!(
            LocalProxyConfig::default()
                .with_bind_addr("0.0.0.0:0".parse().expect("addr"))
                .validate()
                .is_err()
        );
        assert!(
            LocalProxyConfig::default()
                .with_bind_addr("[::1]:0".parse().expect("addr"))
                .validate()
                .is_err()
        );
        assert!(
            LocalProxyConfig::default()
                .with_auth("bad:user", "password")
                .validate()
                .is_err()
        );
        assert!(
            LocalProxyConfig::default()
                .with_auth("user", "bad\npassword")
                .validate()
                .is_err()
        );
        assert!(LocalProxyConfig::default().validate().is_ok());
        let debug = format!(
            "{:?}",
            LocalProxyConfig::default().with_auth("alice", "secret")
        );
        assert!(!debug.contains("alice"));
        assert!(!debug.contains("secret"));
        assert!(debug.contains("[REDACTED]"));
        assert_eq!(
            decode_base64(&encode_base64("alice:s3cret")).as_deref(),
            Some(b"alice:s3cret".as_slice())
        );
        for invalid in ["", "a", "abc", "====", "YWxpY2U", "YWxpY2V=", "YWxp*2U="] {
            assert!(decode_base64(invalid).is_none(), "{invalid}");
        }
    }

    async fn wait_for_idle(server: &LocalProxyServer) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while server.stats().active_connections != 0 {
            assert!(Instant::now() < deadline, "proxy did not become idle");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn encode_base64(input: &str) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bytes = input.as_bytes();
        let mut output = String::new();
        for chunk in bytes.chunks(3) {
            let first = chunk[0];
            let second = chunk.get(1).copied().unwrap_or(0);
            let third = chunk.get(2).copied().unwrap_or(0);
            output.push(TABLE[(first >> 2) as usize] as char);
            output.push(TABLE[(((first & 0x03) << 4) | (second >> 4)) as usize] as char);
            if chunk.len() > 1 {
                output.push(TABLE[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char);
            } else {
                output.push('=');
            }
            if chunk.len() > 2 {
                output.push(TABLE[(third & 0x3f) as usize] as char);
            } else {
                output.push('=');
            }
        }
        output
    }
}

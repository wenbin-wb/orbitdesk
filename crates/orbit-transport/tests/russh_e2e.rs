use std::collections::HashSet;
use std::fs;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use orbit_platform::browser::BrowserCandidate;
use orbit_platform::browser_manager::{
    BrowserChild, BrowserExit, BrowserMachine, BrowserManager, BrowserManagerConfig,
    BrowserManagerDependencies, BrowserManagerError, MachineResolver, ProcessLauncher,
};
use orbit_transport::{
    DirectTcpIpConnector, FixedSshConnectorFactory, HostKeyPolicy, LocalForwardConfig,
    LocalForwardServer, SocksConfig, SshAuth, SshConfig, SshConnection, SshEndpoint,
    SshOutboundProxy, SshSocksSession, SshTimeouts, SshTunnelProvider, TcpTarget, TransportError,
    host_key_fingerprint,
};
use rand::rngs::ThreadRng;
use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelId, ChannelOpenFailure};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const SSH_TIMEOUT: Duration = Duration::from_secs(5);

struct EmbeddedSshServer {
    address: SocketAddr,
    host_key_fingerprint: String,
    cancel: CancellationToken,
    agent_response_seen: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for EmbeddedSshServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl EmbeddedSshServer {
    async fn start(
        password: &str,
        accepted_public_key: Option<PublicKey>,
        mut rng: ThreadRng,
    ) -> Self {
        let host_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("host key");
        let host_key_fingerprint = host_key_fingerprint(host_key.public_key());
        let mut config = server::Config::default();
        config.keys = vec![host_key];
        config.auth_rejection_time = Duration::from_millis(10);
        config.auth_rejection_time_initial = Some(Duration::from_millis(10));
        config.inactivity_timeout = Some(Duration::from_secs(30));
        config.preferred = russh::Preferred {
            kex: std::borrow::Cow::Owned(vec![russh::kex::CURVE25519]),
            ..Default::default()
        };
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ssh");
        let address = listener.local_addr().expect("ssh addr");
        let cancel = CancellationToken::new();
        let shutdown = cancel.clone();
        let password = Arc::<str>::from(password);
        let accepted_public_key = Arc::new(accepted_public_key);
        let agent_response_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let handler_agent_response_seen = Arc::clone(&agent_response_seen);

        tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                    accepted = listener.accept() => match accepted {
                        Ok((socket, _)) => {
                            let config = Arc::clone(&config);
                            let password = Arc::clone(&password);
                            let accepted_public_key = Arc::clone(&accepted_public_key);
                            let handler_agent_response_seen =
                                Arc::clone(&handler_agent_response_seen);
                            tasks.spawn(async move {
                                let handler = TestServerHandler {
                                    password,
                                    accepted_public_key,
                                    shell_channels: HashSet::new(),
                                    agent_channels: HashSet::new(),
                                    pending_agent_channel: None,
                                    agent_response_seen: handler_agent_response_seen,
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
            host_key_fingerprint,
            cancel,
            agent_response_seen,
        }
    }

    fn agent_response_seen(&self) -> bool {
        self.agent_response_seen.load(Ordering::SeqCst)
    }
}

struct TestServerHandler {
    password: Arc<str>,
    accepted_public_key: Arc<Option<PublicKey>>,
    shell_channels: HashSet<ChannelId>,
    agent_channels: HashSet<ChannelId>,
    pending_agent_channel: Option<ChannelId>,
    agent_response_seen: Arc<std::sync::atomic::AtomicBool>,
}

impl server::Handler for TestServerHandler {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        if password == self.password.as_ref() {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        offer: server::PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        if self
            .accepted_public_key
            .as_ref()
            .as_ref()
            .is_some_and(|key| key.key_data() == offer.public_key.key_data())
        {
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
        if self
            .accepted_public_key
            .as_ref()
            .as_ref()
            .is_some_and(|expected| expected.key_data() == key.public_key.key_data())
        {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_openssh_certificate(
        &mut self,
        _user: &str,
        certificate: &russh::keys::Certificate,
    ) -> Result<Auth, Self::Error> {
        if self
            .accepted_public_key
            .as_ref()
            .as_ref()
            .is_some_and(|expected| expected.key_data() == certificate.public_key())
        {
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
        _session: &mut server::Session,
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

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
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

    async fn agent_request(
        &mut self,
        _channel: ChannelId,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }

    async fn channel_open_confirmation(
        &mut self,
        id: ChannelId,
        _max_packet_size: u32,
        _window_size: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.pending_agent_channel == Some(id) {
            self.pending_agent_channel = None;
            session.data(id, vec![0, 0, 0, 1, 11])?;
        }
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.agent_channels.contains(&channel) {
            self.agent_response_seen.store(true, Ordering::SeqCst);
            return Ok(());
        }
        if !self.shell_channels.contains(&channel) {
            return Ok(());
        }
        if data == b"agent\r" || data == b"agent\n" {
            let agent_channel = session.channel_open_agent()?;
            self.agent_channels.insert(agent_channel);
            self.pending_agent_channel = Some(agent_channel);
            return Ok(());
        }
        if data == b"exit\r" || data == b"exit\n" {
            let _ = session.exit_status_request(channel, 0);
            session.close(channel)?;
            return Ok(());
        }
        session.data(channel, data.to_vec())?;
        Ok(())
    }
}

struct EchoServer {
    address: SocketAddr,
    cancel: CancellationToken,
}

impl EchoServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind echo");
        let address = listener.local_addr().expect("echo addr");
        let cancel = CancellationToken::new();
        let shutdown = cancel.clone();
        tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                    accepted = listener.accept() => match accepted {
                        Ok((mut stream, _)) => {
                            tasks.spawn(async move {
                                let (mut reader, mut writer) = stream.split();
                                let _ = tokio::io::copy(&mut reader, &mut writer).await;
                            });
                        }
                        Err(_) => break,
                    }
                }
            }
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
        });
        Self { address, cancel }
    }
}

impl Drop for EchoServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct TestOutboundProxy {
    address: SocketAddr,
    cancel: CancellationToken,
}

impl Drop for TestOutboundProxy {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl TestOutboundProxy {
    async fn socks5(username: Option<&str>, password: Option<&str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind socks proxy");
        let address = listener.local_addr().expect("socks proxy addr");
        let cancel = CancellationToken::new();
        let shutdown = cancel.clone();
        let username = username.map(str::to_owned);
        let password = password.map(str::to_owned);
        tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                    accepted = listener.accept() => match accepted {
                        Ok((mut client, _)) => {
                            let username = username.clone();
                            let password = password.clone();
                            tasks.spawn(async move {
                                let mut greeting = [0_u8; 2];
                                if client.read_exact(&mut greeting).await.is_err() || greeting[0] != 5 {
                                    return;
                                }
                                let mut methods = vec![0_u8; usize::from(greeting[1])];
                                if client.read_exact(&mut methods).await.is_err() {
                                    return;
                                }
                                let method = if username.is_some() { 2 } else { 0 };
                                if client.write_all(&[5, method]).await.is_err() {
                                    return;
                                }
                                if method == 2 {
                                    let mut auth_header = [0_u8; 2];
                                    if client.read_exact(&mut auth_header).await.is_err() {
                                        return;
                                    }
                                    let mut supplied_user =
                                        vec![0_u8; usize::from(auth_header[1])];
                                    if client.read_exact(&mut supplied_user).await.is_err() {
                                        return;
                                    }
                                    let mut length = [0_u8; 1];
                                    if client.read_exact(&mut length).await.is_err() {
                                        return;
                                    }
                                    let mut supplied_password = vec![0_u8; usize::from(length[0])];
                                    if client.read_exact(&mut supplied_password).await.is_err() {
                                        return;
                                    }
                                    let valid = username.as_deref().map(str::as_bytes)
                                        == Some(supplied_user.as_slice())
                                        && password.as_deref().map(str::as_bytes)
                                            == Some(supplied_password.as_slice());
                                    let _ = client
                                        .write_all(&[1, if valid { 0 } else { 1 }])
                                        .await;
                                    if !valid {
                                        return;
                                    }
                                }
                                let mut header = [0_u8; 4];
                                if client.read_exact(&mut header).await.is_err()
                                    || header[..3] != [5, 1, 0]
                                {
                                    return;
                                }
                                let host = match header[3] {
                                    1 => {
                                        let mut octets = [0_u8; 4];
                                        if client.read_exact(&mut octets).await.is_err() {
                                            return;
                                        }
                                        std::net::Ipv4Addr::from(octets).to_string()
                                    }
                                    3 => {
                                        let mut length = [0_u8; 1];
                                        if client.read_exact(&mut length).await.is_err() {
                                            return;
                                        }
                                        let mut host = vec![0_u8; usize::from(length[0])];
                                        if client.read_exact(&mut host).await.is_err() {
                                            return;
                                        }
                                        String::from_utf8_lossy(&host).into_owned()
                                    }
                                    _ => return,
                                };
                                let mut port = [0_u8; 2];
                                if client.read_exact(&mut port).await.is_err() {
                                    return;
                                }
                                let Ok(mut target) =
                                    TcpStream::connect((host.as_str(), u16::from_be_bytes(port)))
                                        .await
                                else {
                                    let _ = client.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                                    return;
                                };
                                if client
                                    .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                let _ = tokio::io::copy_bidirectional(&mut client, &mut target).await;
                            });
                        }
                        Err(_) => break,
                    }
                }
            }
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
        });
        Self { address, cancel }
    }

    async fn http_connect(auth: Option<(&str, &str)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind http proxy");
        let address = listener.local_addr().expect("http proxy addr");
        let cancel = CancellationToken::new();
        let shutdown = cancel.clone();
        let expected = auth.map(|(username, password)| {
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"))
            )
        });
        tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                    accepted = listener.accept() => match accepted {
                        Ok((mut client, _)) => {
                            let expected = expected.clone();
                            tasks.spawn(async move {
                                let mut request = Vec::new();
                                let mut byte = [0_u8; 1];
                                while request.len() < 16 * 1024 {
                                    if client.read_exact(&mut byte).await.is_err() {
                                        return;
                                    }
                                    request.push(byte[0]);
                                    if request.ends_with(b"\r\n\r\n") {
                                        break;
                                    }
                                }
                                let text = String::from_utf8_lossy(&request);
                                let authority = text
                                    .lines()
                                    .next()
                                    .and_then(|line| line.split_whitespace().nth(1));
                                let Some(authority) = authority else {
                                    return;
                                };
                                if let Some(expected) = expected.as_deref()
                                    && !text
                                        .lines()
                                        .any(|line| line.eq_ignore_ascii_case(&format!("Proxy-Authorization: {expected}")))
                                {
                                    let _ = client
                                        .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                                        .await;
                                    return;
                                }
                                let Some((host, port)) = authority.rsplit_once(':') else {
                                    return;
                                };
                                let Ok(port) = port.parse::<u16>() else {
                                    return;
                                };
                                let Ok(mut target) =
                                    TcpStream::connect((host.trim_matches(['[', ']']), port)).await
                                else {
                                    let _ = client
                                        .write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
                                        .await;
                                    return;
                                };
                                if client
                                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                let _ = tokio::io::copy_bidirectional(&mut client, &mut target).await;
                            });
                        }
                        Err(_) => break,
                    }
                }
            }
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
        });
        Self { address, cancel }
    }
}

fn timeouts() -> SshTimeouts {
    SshTimeouts {
        connect: SSH_TIMEOUT,
        handshake: SSH_TIMEOUT,
        channel_open: SSH_TIMEOUT,
        keepalive_interval: Some(Duration::from_secs(10)),
        keepalive_max: 2,
    }
}

fn password_config(server: &EmbeddedSshServer, password: &str) -> SshConfig {
    SshConfig::new(
        SshEndpoint::new("127.0.0.1", server.address.port(), "orbit").expect("endpoint"),
        SshAuth::password(password),
        HostKeyPolicy::pinned_sha256(&server.host_key_fingerprint).expect("pin"),
    )
    .expect("config")
    .with_timeouts(timeouts())
}

async fn socks_connect_proxy(proxy_port: u16, host: &str, target_port: u16) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", proxy_port))
        .await
        .expect("connect proxy");
    stream.write_all(&[5, 1, 0]).await.expect("greeting");
    let mut method = [0_u8; 2];
    stream.read_exact(&mut method).await.expect("method");
    assert_eq!(method, [5, 0]);

    let host = host.as_bytes();
    let mut request = vec![5, 1, 0, 3, host.len() as u8];
    request.extend_from_slice(host);
    request.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&request).await.expect("request");
    let mut reply = [0_u8; 10];
    stream.read_exact(&mut reply).await.expect("reply");
    assert_eq!(reply[0], 5);
    assert_eq!(reply[1], 0, "SOCKS request failed: {reply:?}");
    stream
}

async fn assert_echo<S>(stream: &mut S, payload: &[u8])
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream.write_all(payload).await.expect("write payload");
    let mut echoed = vec![0_u8; payload.len()];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut echoed))
        .await
        .expect("echo timeout")
        .expect("echo read");
    assert_eq!(echoed, payload);
}

#[tokio::test]
async fn password_ssh_direct_tcpip_roundtrips_through_local_socks5() {
    let rng = rand::rng();
    let server = EmbeddedSshServer::start("correct-password", None, rng).await;
    let echo = EchoServer::start().await;
    let config = password_config(&server, "correct-password");

    let connection = Arc::new(
        SshConnection::connect(&config, CancellationToken::new())
            .await
            .expect("connect ssh"),
    );
    assert_eq!(connection.pinned_fingerprint(), server.host_key_fingerprint);
    let proxy = SshSocksSession::start(
        connection.clone(),
        SocksConfig {
            handshake_timeout: SSH_TIMEOUT,
            connect_timeout: SSH_TIMEOUT,
            ..SocksConfig::default()
        },
    )
    .await
    .expect("start socks");

    let mut stream = socks_connect_proxy(proxy.port(), "127.0.0.1", echo.address.port()).await;
    assert_echo(&mut stream, b"socks-through-russh").await;
    drop(stream);

    let mut domain = socks_connect_proxy(proxy.port(), "localhost", echo.address.port()).await;
    assert_echo(&mut domain, b"domain-through-russh").await;
    drop(domain);

    proxy.close().await.expect("close proxy");
    assert!(connection.is_closed().await);
    assert!(connection.close().await.is_ok());
}

#[tokio::test]
async fn ssh_outbound_socks5_and_http_connect_proxy_the_transport_socket() {
    let server = EmbeddedSshServer::start("correct-password", None, rand::rng()).await;
    let echo = EchoServer::start().await;

    let socks = TestOutboundProxy::socks5(Some("alice"), Some("proxy-secret")).await;
    let socks_config = password_config(&server, "correct-password").with_outbound_proxy(
        SshOutboundProxy::socks5_with_auth(
            "127.0.0.1",
            socks.address.port(),
            Some("alice"),
            Some("proxy-secret"),
        )
        .expect("socks proxy"),
    );
    let socks_connection = SshConnection::connect(&socks_config, CancellationToken::new())
        .await
        .expect("connect through SOCKS5");
    let target = TcpTarget::new("127.0.0.1", echo.address.port()).expect("echo target");
    let mut stream = socks_connection
        .open_tcpip(&target, CancellationToken::new())
        .await
        .expect("direct-tcpip through SOCKS5");
    assert_echo(&mut stream, b"socks-outbound-e2e").await;
    drop(stream);
    socks_connection
        .close()
        .await
        .expect("close socks connection");

    let http = TestOutboundProxy::http_connect(Some(("ops", "http-secret"))).await;
    let http_config = password_config(&server, "correct-password").with_outbound_proxy(
        SshOutboundProxy::http_connect_with_auth(
            "127.0.0.1",
            http.address.port(),
            Some("ops"),
            Some("http-secret"),
        )
        .expect("http proxy"),
    );
    let http_connection = SshConnection::connect(&http_config, CancellationToken::new())
        .await
        .expect("connect through HTTP CONNECT");
    let mut stream = http_connection
        .open_tcpip(&target, CancellationToken::new())
        .await
        .expect("direct-tcpip through HTTP CONNECT");
    assert_echo(&mut stream, b"http-outbound-e2e").await;
    drop(stream);
    http_connection
        .close()
        .await
        .expect("close http connection");

    let wrong_auth = password_config(&server, "correct-password").with_outbound_proxy(
        SshOutboundProxy::http_connect_with_auth(
            "127.0.0.1",
            http.address.port(),
            Some("ops"),
            Some("wrong"),
        )
        .expect("http proxy"),
    );
    let error = SshConnection::connect(&wrong_auth, CancellationToken::new())
        .await
        .expect_err("wrong proxy credentials must fail");
    assert!(matches!(error, TransportError::OutboundProxyProtocol(_)));
}

#[cfg(unix)]
#[tokio::test]
async fn ssh_outbound_proxy_command_expands_placeholders_and_tunnels_stream() {
    use std::os::unix::fs::PermissionsExt as _;

    let available = std::process::Command::new("/bin/sh")
        .args(["-c", "command -v nc >/dev/null 2>&1"])
        .status()
        .is_ok_and(|status| status.success());
    if !available {
        return;
    }
    let server = EmbeddedSshServer::start("correct-password", None, rand::rng()).await;
    let directory = tempfile::tempdir().expect("tempdir");
    let helper = directory.path().join("proxy-command.sh");
    fs::write(&helper, "#!/bin/sh\nexec nc \"$1\" \"$2\"\n").expect("write proxy helper");
    let mut permissions = fs::metadata(&helper).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&helper, permissions).expect("chmod");

    let command = format!("{} %h %p", helper.display());
    let config = password_config(&server, "correct-password")
        .with_outbound_proxy(SshOutboundProxy::command(&command).expect("proxy command"));
    let connection = SshConnection::connect(&config, CancellationToken::new())
        .await
        .expect("connect through ProxyCommand");
    let echo = EchoServer::start().await;
    let target = TcpTarget::new("127.0.0.1", echo.address.port()).expect("target");
    assert!(connection.pinned_fingerprint().starts_with("SHA256:"));
    let mut channel = connection
        .open_tcpip(&target, CancellationToken::new())
        .await
        .expect("open channel on target");
    assert_echo(&mut channel, b"proxy-command-e2e").await;
    drop(channel);
    connection.close().await.expect("close");
}

#[cfg(unix)]
#[tokio::test]
async fn ssh_agent_forwarding_relays_frames_to_configured_identity_agent() {
    use orbit_transport::TerminalSize;
    use tokio::net::UnixListener;

    let server = EmbeddedSshServer::start("correct-password", None, rand::rng()).await;
    let directory = tempfile::tempdir().expect("tempdir");
    let socket_path = directory.path().join("agent.sock");
    let listener = UnixListener::bind(&socket_path).expect("bind fake agent");
    let agent_request_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let agent_request_flag = Arc::clone(&agent_request_seen);
    tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        loop {
            let mut length = [0_u8; 4];
            if stream.read_exact(&mut length).await.is_err() {
                break;
            }
            let length = u32::from_be_bytes(length) as usize;
            if length == 0 || length > 1024 * 1024 {
                break;
            }
            let mut request = vec![0_u8; length];
            if stream.read_exact(&mut request).await.is_err() {
                break;
            }
            let response: &[u8] = match request.first().copied() {
                Some(11) => {
                    agent_request_flag.store(true, Ordering::SeqCst);
                    &[12, 0, 0, 0, 0]
                }
                Some(27) => &[6],
                _ => &[5],
            };
            let mut length = (response.len() as u32).to_be_bytes().to_vec();
            length.extend_from_slice(response);
            if stream.write_all(&length).await.is_err() {
                break;
            }
        }
    });

    let config = password_config(&server, "correct-password")
        .with_agent_socket(&socket_path)
        .with_agent_forwarding(true);
    assert!(config.agent_forwarding());
    let connection = SshConnection::connect(&config, CancellationToken::new())
        .await
        .expect("connect with agent forwarding");
    let shell = connection
        .open_shell(
            TerminalSize::new(40, 4).expect("shell size"),
            CancellationToken::new(),
        )
        .await
        .expect("open shell with agent forwarding");
    shell.send_input(b"agent\r").await.expect("request agent");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !server.agent_response_seen() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "forwarded agent response was not observed"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(agent_request_seen.load(Ordering::SeqCst));
    shell.close().await.expect("close shell");
    connection.close().await.expect("close connection");
}

#[tokio::test]
async fn local_port_forward_roundtrips_through_real_ssh_direct_tcpip() {
    let server = EmbeddedSshServer::start("correct-password", None, rand::rng()).await;
    let echo = EchoServer::start().await;
    let config = password_config(&server, "correct-password");
    let connection = Arc::new(
        SshConnection::connect(&config, CancellationToken::new())
            .await
            .expect("connect ssh"),
    );
    let connector: Arc<dyn DirectTcpIpConnector> = connection.clone();
    let forward = LocalForwardServer::start(
        connector,
        LocalForwardConfig {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            target: TcpTarget::new("127.0.0.1", echo.address.port()).expect("target"),
            max_connections: 8,
            connect_timeout: SSH_TIMEOUT,
        },
    )
    .await
    .expect("start local forward");

    let mut stream = TcpStream::connect(forward.local_addr())
        .await
        .expect("connect local forward");
    assert_echo(&mut stream, b"direct-tcpip-forward").await;
    drop(stream);
    forward.close().await;
    assert!(connection.close().await.is_ok());
}

#[tokio::test]
async fn ssh_rejects_wrong_password_and_wrong_pinned_host_key() {
    let rng = rand::rng();
    let server = EmbeddedSshServer::start("correct-password", None, rng).await;

    let wrong_password = password_config(&server, "wrong-password");
    let error = SshConnection::connect(&wrong_password, CancellationToken::new())
        .await
        .expect_err("wrong password");
    assert_eq!(error, TransportError::AuthenticationFailed);

    let wrong_fingerprint = format!("SHA256:{}", "A".repeat(43));
    assert_ne!(wrong_fingerprint, server.host_key_fingerprint);
    let wrong_pin = SshConfig::new(
        SshEndpoint::new("127.0.0.1", server.address.port(), "orbit").expect("endpoint"),
        SshAuth::password("correct-password"),
        HostKeyPolicy::pinned_sha256(&wrong_fingerprint).expect("pin"),
    )
    .expect("config")
    .with_timeouts(timeouts());
    let error = SshConnection::connect(&wrong_pin, CancellationToken::new())
        .await
        .expect_err("wrong host key");
    assert!(
        matches!(error, TransportError::HostKeyMismatch { .. }),
        "unexpected host key error: {error:?}"
    );
}

#[tokio::test]
async fn ssh_proxy_jump_chain_reaches_target_through_multiple_hops() {
    let hop_one = EmbeddedSshServer::start("hop-one-password", None, rand::rng()).await;
    let hop_two = EmbeddedSshServer::start("hop-two-password", None, rand::rng()).await;
    let target = EmbeddedSshServer::start("target-password", None, rand::rng()).await;
    let echo = EchoServer::start().await;

    let hop_one_config = password_config(&hop_one, "hop-one-password");
    let hop_two_config = password_config(&hop_two, "hop-two-password").via(hop_one_config);
    let target_config = password_config(&target, "target-password").via(hop_two_config);
    assert_eq!(target_config.jump_depth(), 2);

    let connection = SshConnection::connect(&target_config, CancellationToken::new())
        .await
        .expect("connect through proxy jump chain");
    assert_eq!(connection.pinned_fingerprint(), target.host_key_fingerprint);
    assert_eq!(connection.jump_hops(), 2);

    let target = TcpTarget::new("127.0.0.1", echo.address.port()).expect("echo target");
    let mut stream = connection
        .open_tcpip(&target, CancellationToken::new())
        .await
        .expect("open direct-tcpip through jump chain");
    let payload = b"multi-hop-direct-tcpip";
    stream.write_all(payload).await.expect("write echo payload");
    let mut echoed = vec![0_u8; payload.len()];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut echoed))
        .await
        .expect("echo timeout")
        .expect("read echo payload");
    assert_eq!(echoed, payload);
    drop(stream);

    connection.close().await.expect("close target connection");
    assert!(connection.is_closed().await);
}

#[tokio::test]
async fn ssh_proxy_jump_chain_reports_hop_auth_and_target_host_key_failures() {
    let hop_one = EmbeddedSshServer::start("hop-one-password", None, rand::rng()).await;
    let hop_two = EmbeddedSshServer::start("hop-two-password", None, rand::rng()).await;
    let target = EmbeddedSshServer::start("target-password", None, rand::rng()).await;

    let wrong_hop_password = password_config(&hop_two, "wrong-hop-two-password")
        .via(password_config(&hop_one, "hop-one-password"));
    let config = password_config(&target, "target-password").via(wrong_hop_password);
    let error = SshConnection::connect(&config, CancellationToken::new())
        .await
        .expect_err("wrong second hop password must fail");
    assert_eq!(error, TransportError::AuthenticationFailed);

    let wrong_target_pin = format!("SHA256:{}", "A".repeat(43));
    let target_with_wrong_pin = SshConfig::new(
        SshEndpoint::new("127.0.0.1", target.address.port(), "orbit").expect("endpoint"),
        SshAuth::password("target-password"),
        HostKeyPolicy::pinned_sha256(&wrong_target_pin).expect("pin"),
    )
    .expect("config")
    .with_timeouts(timeouts())
    .via(
        password_config(&hop_two, "hop-two-password")
            .via(password_config(&hop_one, "hop-one-password")),
    );
    let error = SshConnection::connect(&target_with_wrong_pin, CancellationToken::new())
        .await
        .expect_err("wrong target host key must fail");
    assert!(
        matches!(error, TransportError::HostKeyMismatch { .. }),
        "unexpected target host key error: {error:?}"
    );
}

#[tokio::test]
async fn ssh_proxy_jump_chain_rejects_excessive_depth_before_connecting() {
    let endpoint = SshEndpoint::new("127.0.0.1", 9, "orbit").expect("endpoint");
    let pin = HostKeyPolicy::pinned_sha256(format!("SHA256:{}", "A".repeat(43))).expect("pin");
    let base = SshConfig::new(endpoint.clone(), SshAuth::password("secret"), pin.clone())
        .expect("base")
        .with_timeouts(timeouts());
    let mut nested = base.clone();
    for _ in 0..5 {
        let outer = SshConfig::new(endpoint.clone(), SshAuth::password("secret"), pin.clone())
            .expect("jump")
            .with_timeouts(timeouts());
        nested = outer.via(nested);
    }
    let config = base.via(nested);
    assert_eq!(config.jump_depth(), 6);
    let error = SshConnection::connect(&config, CancellationToken::new())
        .await
        .expect_err("excessive jump depth must fail");
    assert_eq!(
        error,
        TransportError::ProxyJumpLimitExceeded {
            max: orbit_transport::MAX_PROXY_JUMP_HOPS,
        }
    );
}

#[tokio::test]
async fn ssh_connect_honors_handshake_timeout_and_cancellation() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("silent server");
    let address = listener.local_addr().expect("address");
    let silent_server = tokio::spawn(async move {
        let mut sockets = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            sockets.push(socket);
        }
    });

    let base = SshConfig::new(
        SshEndpoint::new("127.0.0.1", address.port(), "orbit").expect("endpoint"),
        SshAuth::password("password"),
        HostKeyPolicy::pinned_sha256(format!("SHA256:{}", "A".repeat(43))).expect("pin"),
    )
    .expect("config");
    let timed = base.clone().with_timeouts(SshTimeouts {
        connect: Duration::from_millis(500),
        handshake: Duration::from_millis(80),
        channel_open: Duration::from_millis(500),
        keepalive_interval: None,
        keepalive_max: 1,
    });
    let error = SshConnection::connect(&timed, CancellationToken::new())
        .await
        .expect_err("handshake must time out");
    assert_eq!(error, TransportError::HandshakeTimeout);

    let cancel = CancellationToken::new();
    let cancel_later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        cancel_later.cancel();
    });
    let slow = base.with_timeouts(SshTimeouts {
        connect: Duration::from_secs(2),
        handshake: Duration::from_secs(2),
        channel_open: Duration::from_secs(2),
        keepalive_interval: None,
        keepalive_max: 1,
    });
    let error = SshConnection::connect(&slow, cancel)
        .await
        .expect_err("connect must be cancelled");
    assert_eq!(error, TransportError::Cancelled);
    silent_server.abort();
}

#[tokio::test]
async fn private_key_authentication_opens_direct_tcpip() {
    let mut rng = rand::rng();
    let user_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("user key");
    let public_key = user_key.public_key().clone();
    let pem = user_key
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .expect("pem")
        .to_string();
    let server = EmbeddedSshServer::start("unused", Some(public_key), rng).await;
    let echo = EchoServer::start().await;
    let config = SshConfig::new(
        SshEndpoint::new("127.0.0.1", server.address.port(), "orbit").expect("endpoint"),
        SshAuth::private_key(pem, None),
        HostKeyPolicy::pinned_sha256(&server.host_key_fingerprint).expect("pin"),
    )
    .expect("config")
    .with_timeouts(timeouts());

    let connection = SshConnection::connect(&config, CancellationToken::new())
        .await
        .expect("key auth");
    let proxy = SshSocksSession::start(
        Arc::new(connection),
        SocksConfig {
            handshake_timeout: SSH_TIMEOUT,
            connect_timeout: SSH_TIMEOUT,
            ..SocksConfig::default()
        },
    )
    .await
    .expect("socks");
    let mut stream = socks_connect_proxy(proxy.port(), "127.0.0.1", echo.address.port()).await;
    assert_echo(&mut stream, b"private-key-ok").await;
    proxy.close().await.expect("close");
}

#[tokio::test]
async fn openssh_user_certificate_authentication_opens_ssh_session() {
    let mut rng = rand::rng();
    let ca_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("CA key");
    let user_key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("user key");
    let mut builder = russh::keys::ssh_key::certificate::Builder::new_with_random_nonce(
        &mut rng,
        user_key.public_key(),
        1,
        2_000_000_000,
    )
    .expect("certificate builder");
    builder.valid_principal("orbit").expect("principal");
    let certificate = builder.sign(&ca_key).expect("sign certificate");
    let pem = user_key
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .expect("private key PEM")
        .to_string();
    let certificate_text = certificate.to_openssh().expect("certificate text");
    let server = EmbeddedSshServer::start("unused", Some(user_key.public_key().clone()), rng).await;
    let config = SshConfig::new(
        SshEndpoint::new("127.0.0.1", server.address.port(), "orbit").expect("endpoint"),
        SshAuth::private_key_certificate(pem, None, certificate_text),
        HostKeyPolicy::pinned_sha256(&server.host_key_fingerprint).expect("pin"),
    )
    .expect("config")
    .with_timeouts(timeouts());
    let echo = EchoServer::start().await;
    let connection = SshConnection::connect(&config, CancellationToken::new())
        .await
        .expect("certificate auth");
    let target = TcpTarget::new("127.0.0.1", echo.address.port()).expect("echo target");
    let mut stream = connection
        .open_tcpip(&target, CancellationToken::new())
        .await
        .expect("direct-tcpip with certificate auth");
    assert_echo(&mut stream, b"certificate-auth-e2e").await;
    drop(stream);
    connection.close().await.expect("close");
}

struct FixedResolver;

#[async_trait]
impl MachineResolver for FixedResolver {
    async fn resolve(
        &self,
        machine_id: &str,
    ) -> Result<Option<BrowserMachine>, BrowserManagerError> {
        if machine_id == "machine-a" {
            Ok(Some(BrowserMachine {
                id: machine_id.to_owned(),
                name: "Machine A".to_owned(),
                online: true,
            }))
        } else {
            Ok(None)
        }
    }
}

struct FakeChild {
    pid: u32,
    exit_tx: watch::Sender<Option<BrowserExit>>,
}

#[async_trait]
impl BrowserChild for FakeChild {
    fn pid(&self) -> u32 {
        self.pid
    }

    async fn wait(&self) -> BrowserExit {
        let mut receiver = self.exit_tx.subscribe();
        match receiver.wait_for(Option::is_some).await {
            Ok(value) => value
                .as_ref()
                .cloned()
                .unwrap_or_else(|| BrowserExit::exited(None)),
            Err(_) => BrowserExit::exited(None),
        }
    }

    fn request_terminate(&self) {
        self.exit_tx
            .send_replace(Some(BrowserExit::exited(Some(0))));
    }

    fn force_terminate(&self) {
        self.exit_tx
            .send_replace(Some(BrowserExit::exited(Some(137))));
    }
}

struct FakeLauncher {
    arguments: Mutex<Vec<Vec<String>>>,
    next_pid: AtomicU32,
}

#[async_trait]
impl ProcessLauncher for FakeLauncher {
    async fn launch(
        &self,
        _executable: &std::path::Path,
        arguments: &[String],
    ) -> Result<Box<dyn BrowserChild>, String> {
        self.arguments
            .lock()
            .expect("launcher lock")
            .push(arguments.to_vec());
        let (exit_tx, _) = watch::channel(None);
        Ok(Box::new(FakeChild {
            pid: self.next_pid.fetch_add(1, Ordering::SeqCst),
            exit_tx,
        }))
    }
}

#[tokio::test]
async fn browser_manager_uses_real_ssh_socks_tunnel_and_closes_it() {
    let rng = rand::rng();
    let server = EmbeddedSshServer::start("browser-password", None, rng).await;
    let echo = EchoServer::start().await;
    let config = password_config(&server, "browser-password");
    let factory = Arc::new(FixedSshConnectorFactory::new("machine-a", config));
    let tunnel = Arc::new(SshTunnelProvider::new(
        factory,
        SocksConfig {
            handshake_timeout: SSH_TIMEOUT,
            connect_timeout: SSH_TIMEOUT,
            ..SocksConfig::default()
        },
    ));
    let launcher = Arc::new(FakeLauncher {
        arguments: Mutex::new(Vec::new()),
        next_pid: AtomicU32::new(7000),
    });
    let temporary = tempfile::tempdir().expect("tempdir");
    let browser_path = temporary.path().join("chrome");
    std::fs::write(&browser_path, b"fake").expect("browser file");
    let browser_path_for_finder = browser_path.clone();
    let manager = BrowserManager::with_dependencies(
        BrowserManagerConfig::new(temporary.path().join("user-data")),
        BrowserManagerDependencies {
            tunnel,
            resolver: Arc::new(FixedResolver),
            launcher: Some(launcher.clone()),
            browser_finder: Some(Arc::new(move || {
                Some(BrowserCandidate {
                    id: "chrome".to_owned(),
                    name: "Google Chrome".to_owned(),
                    executable: browser_path_for_finder.clone(),
                })
            })),
            event_handler: None,
        },
    );

    let opened = tokio::time::timeout(
        Duration::from_secs(10),
        manager.open("machine-a", "grafana:3000"),
    )
    .await
    .expect("open timeout")
    .expect("open browser");
    assert_eq!(opened.machine_id, "machine-a");
    assert!(!opened.reused);
    let launch = launcher.arguments.lock().expect("launcher lock").clone();
    assert_eq!(launch.len(), 1);
    assert!(
        launch[0].iter().any(|argument| argument
            == &format!("--proxy-server=socks5://127.0.0.1:{}", opened.proxy_port))
    );
    assert!(
        launch[0]
            .iter()
            .any(|argument| argument == "http://grafana:3000/")
    );

    let mut stream = socks_connect_proxy(opened.proxy_port, "127.0.0.1", echo.address.port()).await;
    assert_echo(&mut stream, b"browser-manager-real-ssh").await;
    drop(stream);

    manager.close_all().await;
    assert!(manager.list().is_empty());
    assert!(
        tokio::time::timeout(
            Duration::from_secs(2),
            TcpStream::connect(("127.0.0.1", opened.proxy_port))
        )
        .await
        .is_err()
            || TcpStream::connect(("127.0.0.1", opened.proxy_port))
                .await
                .is_err()
    );
}

#[tokio::test]
async fn ssh_tunnel_provider_reports_error_when_server_disconnects() {
    let rng = rand::rng();
    let server = EmbeddedSshServer::start("provider-password", None, rng).await;
    let echo = EchoServer::start().await;
    let config = password_config(&server, "provider-password");
    let factory = Arc::new(FixedSshConnectorFactory::new("machine-a", config));
    let provider = SshTunnelProvider::new(
        factory,
        SocksConfig {
            handshake_timeout: SSH_TIMEOUT,
            connect_timeout: SSH_TIMEOUT,
            ..SocksConfig::default()
        },
    );
    let mut events = orbit_platform::browser_manager::TunnelProvider::subscribe(&provider)
        .expect("tunnel events");
    let machine = BrowserMachine {
        id: "machine-a".to_owned(),
        name: "Machine A".to_owned(),
        online: true,
    };
    let tunnel_id = "external-browser:machine-a";
    let port =
        orbit_platform::browser_manager::TunnelProvider::open_socks(&provider, &machine, tunnel_id)
            .await
            .expect("open socks");
    let mut stream = socks_connect_proxy(port, "127.0.0.1", echo.address.port()).await;
    assert_echo(&mut stream, b"before-disconnect").await;
    drop(stream);

    server.cancel.cancel();
    let event = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = events.recv().await.expect("event");
            if event.status == "error" {
                return event;
            }
        }
    })
    .await
    .expect("disconnect event timeout");
    assert_eq!(event.tunnel_id, tunnel_id);
    assert!(event.error.contains("SSH_ABORTED"));
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

#[tokio::test]
async fn host_key_probe_captures_the_server_key_without_authenticating() {
    let rng = rand::rng();
    let server = EmbeddedSshServer::start("unused-password", None, rng).await;
    let probe = orbit_transport::probe_host_key(
        "127.0.0.1",
        server.address.port(),
        CancellationToken::new(),
        timeouts(),
    )
    .await
    .expect("probe host key");
    assert_eq!(probe.fingerprint, server.host_key_fingerprint);
    assert_eq!(probe.algorithm, "ssh-ed25519");
    assert!(probe.public_key.starts_with("ssh-ed25519 "));
}

#[tokio::test]
async fn ssh_shell_streams_pty_data_resizes_and_reports_exit() {
    let rng = rand::rng();
    let server = EmbeddedSshServer::start("shell-password", None, rng).await;
    let config = password_config(&server, "shell-password");
    let connection = SshConnection::connect(&config, CancellationToken::new())
        .await
        .expect("connect ssh");
    let mut shell = connection
        .open_shell(
            orbit_transport::TerminalSize::new(100, 30).expect("size"),
            CancellationToken::new(),
        )
        .await
        .expect("open shell");

    shell.send_input(b"hello shell\r").await.expect("input");
    let mut output = Vec::new();
    while !output.windows(11).any(|window| window == b"hello shell") {
        match tokio::time::timeout(Duration::from_secs(5), shell.next_event())
            .await
            .expect("event timeout")
        {
            Some(orbit_transport::TerminalEvent::Data(data)) => output.extend(data),
            Some(orbit_transport::TerminalEvent::Closed) | None => {
                panic!("shell closed before echo")
            }
            Some(_) => {}
        }
    }
    shell
        .resize(orbit_transport::TerminalSize::new(120, 40).expect("size"))
        .await
        .expect("resize");
    shell.send_input(b"exit\r").await.expect("exit");

    let mut exit_code = None;
    let mut closed = false;
    for _ in 0..10 {
        match tokio::time::timeout(Duration::from_secs(5), shell.next_event())
            .await
            .expect("exit timeout")
        {
            Some(orbit_transport::TerminalEvent::ExitStatus(code)) => exit_code = Some(code),
            Some(orbit_transport::TerminalEvent::Closed) | None => {
                closed = true;
                break;
            }
            Some(_) => {}
        }
    }
    assert_eq!(exit_code, Some(0));
    assert!(closed);
}

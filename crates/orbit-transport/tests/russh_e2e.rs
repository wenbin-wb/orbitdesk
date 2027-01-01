use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use orbit_platform::browser::BrowserCandidate;
use orbit_platform::browser_manager::{
    BrowserChild, BrowserExit, BrowserMachine, BrowserManager, BrowserManagerConfig,
    BrowserManagerDependencies, BrowserManagerError, MachineResolver, ProcessLauncher,
};
use orbit_transport::{
    DirectTcpIpConnector, FixedSshConnectorFactory, HostKeyPolicy, LocalForwardConfig,
    LocalForwardServer, SocksConfig, SshAuth, SshConfig, SshConnection, SshEndpoint,
    SshSocksSession, SshTimeouts, SshTunnelProvider, TcpTarget, TransportError,
    host_key_fingerprint,
};
use rand::rngs::ThreadRng;
use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelId, ChannelOpenFailure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const SSH_TIMEOUT: Duration = Duration::from_secs(5);

struct EmbeddedSshServer {
    address: SocketAddr,
    host_key_fingerprint: String,
    cancel: CancellationToken,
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
                            tasks.spawn(async move {
                                let handler = TestServerHandler {
                                    password,
                                    accepted_public_key,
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
        }
    }
}

struct TestServerHandler {
    password: Arc<str>,
    accepted_public_key: Arc<Option<PublicKey>>,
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
        session.channel_success(channel)?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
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

async fn assert_echo(stream: &mut TcpStream, payload: &[u8]) {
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

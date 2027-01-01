use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

use crate::connector::DirectTcpIpConnector;
use crate::error::TransportError;
use crate::target::TcpTarget;

const SOCKS_VERSION: u8 = 0x05;
const METHOD_NO_AUTH: u8 = 0x00;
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
const GRACEFUL_CLOSE_WAIT: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy)]
pub struct SocksConfig {
    pub bind_addr: SocketAddr,
    pub max_connections: usize,
    pub handshake_timeout: Duration,
    pub connect_timeout: Duration,
}

impl Default for SocksConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            max_connections: 128,
            handshake_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(20),
        }
    }
}

pub struct SocksServer {
    local_addr: SocketAddr,
    cancel: CancellationToken,
    _done_tx: watch::Sender<bool>,
    done_rx: watch::Receiver<bool>,
}

impl std::fmt::Debug for SocksServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SocksServer")
            .field("local_addr", &self.local_addr)
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl SocksServer {
    pub async fn start(
        connector: Arc<dyn DirectTcpIpConnector>,
        config: SocksConfig,
    ) -> Result<Arc<Self>, TransportError> {
        if !config.bind_addr.ip().is_loopback() || config.max_connections == 0 {
            return Err(TransportError::SocksProtocol(
                "SOCKS 服务必须绑定回环地址且连接上限大于 0".to_owned(),
            ));
        }
        let listener = TcpListener::bind(config.bind_addr).await?;
        let local_addr = listener.local_addr()?;
        let cancel = CancellationToken::new();
        let (done_tx, done_rx) = watch::channel(false);
        let server_cancel = cancel.clone();
        let server_done = done_tx.clone();
        tokio::spawn(async move {
            run_accept_loop(listener, connector, config, server_cancel).await;
            server_done.send_replace(true);
        });
        Ok(Arc::new(Self {
            local_addr,
            cancel,
            _done_tx: done_tx,
            done_rx,
        }))
    }

    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub const fn port(&self) -> u16 {
        self.local_addr.port()
    }

    pub fn is_closed(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub async fn close(&self) {
        if !self.cancel.is_cancelled() {
            self.cancel.cancel();
        }
        let mut done = self.done_rx.clone();
        if *done.borrow() {
            return;
        }
        let _ = done.wait_for(|value| *value).await;
    }
}

impl Drop for SocksServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn run_accept_loop(
    listener: TcpListener,
    connector: Arc<dyn DirectTcpIpConnector>,
    config: SocksConfig,
    cancel: CancellationToken,
) {
    let permits = Arc::new(Semaphore::new(config.max_connections));
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                if let Err(error) = result {
                    tracing::debug!(%error, "SOCKS connection task ended unexpectedly");
                }
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let Ok(permit) = permits.clone().try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let connector = Arc::clone(&connector);
                    let connection_cancel = cancel.child_token();
                    tasks.spawn(async move {
                        let _permit = permit;
                        if let Err(error) =
                            handle_client(stream, connector, config, connection_cancel).await
                        {
                            tracing::debug!(code = error.code(), "SOCKS client ended with error");
                        }
                    });
                }
                Err(error) => {
                    tracing::debug!(%error, "SOCKS listener accept failed");
                    sleep(Duration::from_millis(20)).await;
                }
            },
        }
    }
    drop(listener);
    let graceful = async { while tasks.join_next().await.is_some() {} };
    if timeout(GRACEFUL_CLOSE_WAIT, graceful).await.is_err() {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }
}

async fn handle_client(
    mut client: TcpStream,
    connector: Arc<dyn DirectTcpIpConnector>,
    config: SocksConfig,
    cancel: CancellationToken,
) -> Result<(), TransportError> {
    let _ = client.set_nodelay(true);

    let mut greeting = [0_u8; 2];
    read_exact_timeout(&mut client, &mut greeting, config.handshake_timeout).await?;
    if greeting[0] != SOCKS_VERSION || greeting[1] == 0 {
        return Err(TransportError::SocksProtocol(
            "SOCKS5 greeting 无效".to_owned(),
        ));
    }
    let mut methods = vec![0_u8; usize::from(greeting[1])];
    read_exact_timeout(&mut client, &mut methods, config.handshake_timeout).await?;
    if !methods.contains(&METHOD_NO_AUTH) {
        client
            .write_all(&[SOCKS_VERSION, METHOD_NO_ACCEPTABLE])
            .await?;
        return Ok(());
    }
    client.write_all(&[SOCKS_VERSION, METHOD_NO_AUTH]).await?;

    let mut header = [0_u8; 4];
    read_exact_timeout(&mut client, &mut header, config.handshake_timeout).await?;
    if header[0] != SOCKS_VERSION {
        return Err(TransportError::SocksProtocol(
            "SOCKS5 request 版本无效".to_owned(),
        ));
    }
    if header[1] != CMD_CONNECT {
        // Consume the rest of the request before answering: closing a socket
        // that still has unread data makes Windows reset the connection, which
        // would discard the reply before the client can read it.
        let _ = discard_request_payload(&mut client, config.handshake_timeout).await;
        send_reply(&mut client, REPLY_COMMAND_NOT_SUPPORTED).await?;
        let _ = client.shutdown().await;
        return Err(TransportError::SocksRejected(REPLY_COMMAND_NOT_SUPPORTED));
    }
    if header[2] != 0 {
        send_reply(&mut client, REPLY_GENERAL_FAILURE).await?;
        return Err(TransportError::SocksProtocol(
            "SOCKS5 RSV 字段必须为 0".to_owned(),
        ));
    }

    let host = match header[3] {
        ATYP_IPV4 => {
            let mut octets = [0_u8; 4];
            read_exact_timeout(&mut client, &mut octets, config.handshake_timeout).await?;
            std::net::Ipv4Addr::from(octets).to_string()
        }
        ATYP_IPV6 => {
            let mut octets = [0_u8; 16];
            read_exact_timeout(&mut client, &mut octets, config.handshake_timeout).await?;
            std::net::Ipv6Addr::from(octets).to_string()
        }
        ATYP_DOMAIN => {
            let mut length = [0_u8; 1];
            read_exact_timeout(&mut client, &mut length, config.handshake_timeout).await?;
            let length = usize::from(length[0]);
            if length == 0 {
                send_reply(&mut client, REPLY_GENERAL_FAILURE).await?;
                return Err(TransportError::InvalidTarget);
            }
            let mut host = vec![0_u8; length];
            read_exact_timeout(&mut client, &mut host, config.handshake_timeout).await?;
            String::from_utf8(host).map_err(|_| TransportError::InvalidTarget)?
        }
        _ => {
            send_reply(&mut client, REPLY_ADDRESS_TYPE_NOT_SUPPORTED).await?;
            return Err(TransportError::SocksRejected(
                REPLY_ADDRESS_TYPE_NOT_SUPPORTED,
            ));
        }
    };

    let mut port_bytes = [0_u8; 2];
    read_exact_timeout(&mut client, &mut port_bytes, config.handshake_timeout).await?;
    let port = u16::from_be_bytes(port_bytes);
    let target = match TcpTarget::new(&host, port) {
        Ok(target) => target,
        Err(error) => {
            send_reply(&mut client, REPLY_GENERAL_FAILURE).await?;
            return Err(error);
        }
    };

    let connect = connector.open_tcpip(&target, cancel.child_token());
    let mut remote = tokio::select! {
        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
        result = timeout(config.connect_timeout, connect) => match result {
            Ok(Ok(remote)) => remote,
            Ok(Err(error)) => {
                send_reply(&mut client, reply_for_connect_error(&error)).await?;
                return Err(error);
            }
            Err(_) => {
                send_reply(&mut client, REPLY_TTL_EXPIRED).await?;
                return Err(TransportError::ConnectTimeout);
            }
        },
    };

    send_reply(&mut client, REPLY_SUCCEEDED).await?;
    tokio::select! {
        _ = cancel.cancelled() => Ok(()),
        result = copy_bidirectional(&mut client, &mut *remote) => {
            match result {
                Ok(_) => Ok(()),
                Err(error) if is_normal_disconnect(&error) => Ok(()),
                Err(error) => Err(TransportError::from(error)),
            }
        }
    }
}

fn reply_for_connect_error(error: &TransportError) -> u8 {
    match error {
        TransportError::InvalidTarget => REPLY_ADDRESS_TYPE_NOT_SUPPORTED,
        TransportError::ConnectionLimitReached => REPLY_GENERAL_FAILURE,
        _ => REPLY_CONNECTION_REFUSED,
    }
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

async fn read_exact_timeout(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    duration: Duration,
) -> Result<(), TransportError> {
    match timeout(duration, stream.read_exact(buffer)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => Err(TransportError::from(error)),
        Err(_) => Err(TransportError::SocksProtocol("SOCKS5 握手超时".to_owned())),
    }
}

async fn discard_request_payload(
    stream: &mut TcpStream,
    duration: Duration,
) -> Result<(), TransportError> {
    let mut address_type = [0_u8; 1];
    read_exact_timeout(stream, &mut address_type, duration).await?;
    match address_type[0] {
        ATYP_IPV4 => {
            let mut rest = [0_u8; 6];
            read_exact_timeout(stream, &mut rest, duration).await?;
        }
        ATYP_IPV6 => {
            let mut rest = [0_u8; 18];
            read_exact_timeout(stream, &mut rest, duration).await?;
        }
        ATYP_DOMAIN => {
            let mut length = [0_u8; 1];
            read_exact_timeout(stream, &mut length, duration).await?;
            let mut rest = vec![0_u8; usize::from(length[0]) + 2];
            read_exact_timeout(stream, &mut rest, duration).await?;
        }
        _ => {}
    }
    Ok(())
}

async fn send_reply(stream: &mut TcpStream, code: u8) -> Result<(), TransportError> {
    let reply = [
        SOCKS_VERSION,
        code,
        0x00,
        ATYP_IPV4,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
    ];
    stream.write_all(&reply).await.map_err(TransportError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct LocalConnector {
        closed: AtomicBool,
    }

    #[async_trait]
    impl DirectTcpIpConnector for LocalConnector {
        async fn open_tcpip(
            &self,
            target: &TcpTarget,
            _cancel: CancellationToken,
        ) -> Result<Box<dyn crate::connector::TunnelStream>, TransportError> {
            let stream = TcpStream::connect((target.host(), target.port())).await?;
            Ok(Box::new(stream))
        }

        async fn is_closed(&self) -> bool {
            self.closed.load(Ordering::SeqCst)
        }

        async fn close(&self) -> Result<(), TransportError> {
            self.closed.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    struct FailingConnector {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl DirectTcpIpConnector for FailingConnector {
        async fn open_tcpip(
            &self,
            _target: &TcpTarget,
            _cancel: CancellationToken,
        ) -> Result<Box<dyn crate::connector::TunnelStream>, TransportError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(TransportError::ChannelOpenFailed(
                "simulated channel failure".to_owned(),
            ))
        }

        async fn is_closed(&self) -> bool {
            false
        }

        async fn close(&self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    async fn start_echo() -> (SocketAddr, CancellationToken) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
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

    async fn open_socks(server: &SocksServer, target: &str, port: u16) -> TcpStream {
        let mut stream = TcpStream::connect(server.local_addr()).await.unwrap();
        stream.write_all(&[5, 1, 0]).await.unwrap();
        let mut response = [0_u8; 2];
        stream.read_exact(&mut response).await.unwrap();
        assert_eq!(response, [5, 0]);

        let target_bytes = target.as_bytes();
        let mut request = vec![5, 1, 0, 3, target_bytes.len() as u8];
        request.extend_from_slice(target_bytes);
        request.extend_from_slice(&port.to_be_bytes());
        stream.write_all(&request).await.unwrap();
        let mut reply = [0_u8; 10];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[0..2], [5, 0]);
        stream
    }

    async fn open_socks_ipv6(
        server: &SocksServer,
        target: std::net::Ipv6Addr,
        port: u16,
    ) -> TcpStream {
        let mut stream = TcpStream::connect(server.local_addr()).await.unwrap();
        stream.write_all(&[5, 1, 0]).await.unwrap();
        let mut response = [0_u8; 2];
        stream.read_exact(&mut response).await.unwrap();
        assert_eq!(response, [5, 0]);

        let mut request = vec![5, 1, 0, ATYP_IPV6];
        request.extend_from_slice(&target.octets());
        request.extend_from_slice(&port.to_be_bytes());
        stream.write_all(&request).await.unwrap();
        let mut reply = [0_u8; 10];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[0..2], [5, 0]);
        stream
    }

    #[tokio::test]
    async fn socks5_connect_roundtrips_ipv4_and_domain_targets() {
        let (echo_addr, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector {
            closed: AtomicBool::new(false),
        });
        let server = SocksServer::start(connector, SocksConfig::default())
            .await
            .unwrap();

        let mut ipv4 = open_socks(&server, "127.0.0.1", echo_addr.port()).await;
        ipv4.write_all(b"hello-v4").await.unwrap();
        let mut echoed = [0_u8; 8];
        ipv4.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"hello-v4");

        let mut domain = open_socks(&server, "localhost", echo_addr.port()).await;
        domain.write_all(b"hello-domain").await.unwrap();
        let mut echoed = [0_u8; 12];
        domain.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"hello-domain");

        server.close().await;
        echo_cancel.cancel();
        assert!(TcpStream::connect(server.local_addr()).await.is_err());
    }

    #[tokio::test]
    async fn socks5_connect_supports_ipv6_targets_when_loopback_is_available() {
        let Ok(listener) = TcpListener::bind("[::1]:0").await else {
            return;
        };
        let echo_addr = listener.local_addr().unwrap();
        let echo_cancel = CancellationToken::new();
        let token = echo_cancel.clone();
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
        let connector = Arc::new(LocalConnector {
            closed: AtomicBool::new(false),
        });
        let server = SocksServer::start(connector, SocksConfig::default())
            .await
            .unwrap();
        let mut stream =
            open_socks_ipv6(&server, std::net::Ipv6Addr::LOCALHOST, echo_addr.port()).await;
        stream.write_all(b"hello-v6").await.unwrap();
        let mut echoed = [0_u8; 8];
        stream.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"hello-v6");
        server.close().await;
        echo_cancel.cancel();
    }

    #[tokio::test]
    async fn socks5_rejects_unsupported_auth_commands_types_and_ports() {
        let connector = Arc::new(LocalConnector {
            closed: AtomicBool::new(false),
        });
        let server = SocksServer::start(connector, SocksConfig::default())
            .await
            .unwrap();

        let mut no_auth = TcpStream::connect(server.local_addr()).await.unwrap();
        no_auth.write_all(&[5, 1, 2]).await.unwrap();
        let mut method_reply = [0_u8; 2];
        no_auth.read_exact(&mut method_reply).await.unwrap();
        assert_eq!(method_reply, [5, 0xff]);

        let mut udp = TcpStream::connect(server.local_addr()).await.unwrap();
        udp.write_all(&[5, 1, 0]).await.unwrap();
        let mut method_reply = [0_u8; 2];
        udp.read_exact(&mut method_reply).await.unwrap();
        udp.write_all(&[5, 3, 0, 1, 127, 0, 0, 1, 0, 80])
            .await
            .unwrap();
        let mut reply = [0_u8; 10];
        udp.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], REPLY_COMMAND_NOT_SUPPORTED);

        let mut bad_atyp = TcpStream::connect(server.local_addr()).await.unwrap();
        bad_atyp.write_all(&[5, 1, 0]).await.unwrap();
        bad_atyp.read_exact(&mut method_reply).await.unwrap();
        bad_atyp.write_all(&[5, 1, 0, 9]).await.unwrap();
        bad_atyp.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], REPLY_ADDRESS_TYPE_NOT_SUPPORTED);

        let mut zero_port = TcpStream::connect(server.local_addr()).await.unwrap();
        zero_port.write_all(&[5, 1, 0]).await.unwrap();
        zero_port.read_exact(&mut method_reply).await.unwrap();
        zero_port
            .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, 0, 0])
            .await
            .unwrap();
        zero_port.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], REPLY_GENERAL_FAILURE);

        server.close().await;
    }

    #[tokio::test]
    async fn connector_failure_returns_refused_reply_and_close_stops_active_streams() {
        let failing = Arc::new(FailingConnector {
            calls: AtomicUsize::new(0),
        });
        let server = SocksServer::start(failing.clone(), SocksConfig::default())
            .await
            .unwrap();
        let mut stream = TcpStream::connect(server.local_addr()).await.unwrap();
        stream.write_all(&[5, 1, 0]).await.unwrap();
        let mut method_reply = [0_u8; 2];
        stream.read_exact(&mut method_reply).await.unwrap();
        stream
            .write_all(&[5, 1, 0, 3, 4, b'e', b'c', b'h', b'o', 0, 80])
            .await
            .unwrap();
        let mut reply = [0_u8; 10];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], REPLY_CONNECTION_REFUSED);
        assert_eq!(failing.calls.load(Ordering::SeqCst), 1);
        server.close().await;

        let (echo_addr, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector {
            closed: AtomicBool::new(false),
        });
        let active = SocksServer::start(connector, SocksConfig::default())
            .await
            .unwrap();
        let mut stream = open_socks(&active, "127.0.0.1", echo_addr.port()).await;
        stream.write_all(b"still-open").await.unwrap();
        let mut echoed = [0_u8; 10];
        stream.read_exact(&mut echoed).await.unwrap();
        active.close().await;
        let mut eof = [0_u8; 1];
        let read = timeout(Duration::from_secs(1), stream.read(&mut eof))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read, 0);
        echo_cancel.cancel();
    }

    #[tokio::test]
    async fn connection_limit_rejects_excess_sessions_without_blocking_server() {
        let (echo_addr, echo_cancel) = start_echo().await;
        let connector = Arc::new(LocalConnector {
            closed: AtomicBool::new(false),
        });
        let server = SocksServer::start(
            connector,
            SocksConfig {
                max_connections: 1,
                ..SocksConfig::default()
            },
        )
        .await
        .unwrap();
        let mut first = open_socks(&server, "127.0.0.1", echo_addr.port()).await;
        first.write_all(b"a").await.unwrap();
        let mut byte = [0_u8; 1];
        first.read_exact(&mut byte).await.unwrap();

        let mut second = TcpStream::connect(server.local_addr()).await.unwrap();
        second.write_all(&[5, 1, 0]).await.unwrap();
        let mut reply = [0_u8; 2];
        match timeout(Duration::from_secs(1), second.read(&mut reply)).await {
            Ok(Ok(0)) => {}
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("expected rejected connection, got {other:?}"),
        }

        drop(first);
        sleep(Duration::from_millis(100)).await;
        let third = open_socks(&server, "127.0.0.1", echo_addr.port()).await;
        drop(third);
        server.close().await;
        echo_cancel.cancel();
    }
}

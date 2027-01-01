use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::copy_bidirectional;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

use crate::connector::DirectTcpIpConnector;
use crate::error::TransportError;
use crate::target::TcpTarget;

const GRACEFUL_CLOSE_WAIT: Duration = Duration::from_millis(250);

#[derive(Debug, Clone)]
pub struct LocalForwardConfig {
    pub bind_addr: SocketAddr,
    pub target: TcpTarget,
    pub max_connections: usize,
    pub connect_timeout: Duration,
}

impl LocalForwardConfig {
    pub fn loopback(local_port: u16, target: TcpTarget) -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], local_port)),
            target,
            max_connections: 64,
            connect_timeout: Duration::from_secs(20),
        }
    }
}

pub struct LocalForwardServer {
    local_addr: SocketAddr,
    cancel: CancellationToken,
    _done_tx: watch::Sender<bool>,
    done_rx: watch::Receiver<bool>,
}

impl std::fmt::Debug for LocalForwardServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalForwardServer")
            .field("local_addr", &self.local_addr)
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl LocalForwardServer {
    pub async fn start(
        connector: Arc<dyn DirectTcpIpConnector>,
        config: LocalForwardConfig,
    ) -> Result<Arc<Self>, TransportError> {
        if !config.bind_addr.ip().is_loopback() || config.max_connections == 0 {
            return Err(TransportError::Ssh(
                "本地转发必须绑定回环地址且连接上限大于 0".to_owned(),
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

impl Drop for LocalForwardServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn run_accept_loop(
    listener: TcpListener,
    connector: Arc<dyn DirectTcpIpConnector>,
    config: LocalForwardConfig,
    cancel: CancellationToken,
) {
    let permits = Arc::new(Semaphore::new(config.max_connections));
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let Ok(permit) = permits.clone().try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let connector = Arc::clone(&connector);
                    let connection_cancel = cancel.child_token();
                    let target = config.target.clone();
                    let connect_timeout = config.connect_timeout;
                    tasks.spawn(async move {
                        let _permit = permit;
                        let _ = forward_connection(
                            stream,
                            connector,
                            target,
                            connect_timeout,
                            connection_cancel,
                        )
                        .await;
                    });
                }
                Err(_) => sleep(Duration::from_millis(20)).await,
            }
        }
    }
    drop(listener);
    let graceful = async { while tasks.join_next().await.is_some() {} };
    if timeout(GRACEFUL_CLOSE_WAIT, graceful).await.is_err() {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }
}

async fn forward_connection(
    mut client: tokio::net::TcpStream,
    connector: Arc<dyn DirectTcpIpConnector>,
    target: TcpTarget,
    connect_timeout: Duration,
    cancel: CancellationToken,
) -> Result<(), TransportError> {
    let _ = client.set_nodelay(true);
    let mut tunnel = tokio::select! {
        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
        result = timeout(
            connect_timeout,
            connector.open_tcpip(&target, cancel.clone()),
        ) => match result {
            Ok(result) => result?,
            Err(_) => return Err(TransportError::ConnectTimeout),
        }
    };
    tokio::select! {
        result = copy_bidirectional(&mut client, &mut tunnel) => {
            result.map(|_| ()).map_err(TransportError::from)
        }
        _ = cancel.cancelled() => Err(TransportError::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;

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

    #[tokio::test]
    async fn local_forward_relays_loopback_traffic_and_releases_listener() {
        let echo_listener = TcpListener::bind("127.0.0.1:0").await.expect("echo bind");
        let echo_addr = echo_listener.local_addr().expect("echo addr");
        tokio::spawn(async move {
            let (mut stream, _) = echo_listener.accept().await.expect("echo accept");
            let mut buffer = [0_u8; 32];
            let read = stream.read(&mut buffer).await.expect("echo read");
            stream.write_all(&buffer[..read]).await.expect("echo write");
        });
        let target = TcpTarget::new("127.0.0.1", echo_addr.port()).expect("target");
        let server = LocalForwardServer::start(
            Arc::new(LocalConnector {
                closed: AtomicBool::new(false),
            }),
            LocalForwardConfig::loopback(0, target),
        )
        .await
        .expect("forward server");
        let local_addr = server.local_addr();

        let mut client = TcpStream::connect(local_addr)
            .await
            .expect("connect forward");
        client.write_all(b"ping").await.expect("write");
        let mut echoed = [0_u8; 4];
        client.read_exact(&mut echoed).await.expect("read");
        assert_eq!(&echoed, b"ping");

        server.close().await;
        assert!(server.is_closed());
        assert!(TcpStream::connect(local_addr).await.is_err());
    }

    #[tokio::test]
    async fn local_forward_rejects_non_loopback_bind() {
        let target = TcpTarget::new("127.0.0.1", 80).expect("target");
        let mut config = LocalForwardConfig::loopback(0, target);
        config.bind_addr = SocketAddr::from(([0, 0, 0, 0], 0));
        let result = LocalForwardServer::start(
            Arc::new(LocalConnector {
                closed: AtomicBool::new(false),
            }),
            config,
        )
        .await;
        assert!(result.is_err());
    }
}

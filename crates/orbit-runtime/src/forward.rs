use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use orbit_transport::{
    DirectTcpIpConnector, LocalForwardConfig, LocalForwardServer, LocalProxyConfig,
    LocalProxyServer, LocalProxyStats, RemoteForward, SshConfig, SshConnection, TcpTarget,
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::error::RuntimeError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortForwardInfo {
    pub id: u64,
    pub node_id: String,
    pub node_name: String,
    pub local_address: SocketAddr,
    pub remote_host: String,
    pub remote_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePortForwardInfo {
    pub id: u64,
    pub node_id: String,
    pub node_name: String,
    pub bind_host: String,
    pub bind_port: u16,
    pub local_host: String,
    pub local_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalProxyInfo {
    pub id: u64,
    pub node_id: String,
    pub node_name: String,
    pub local_address: SocketAddr,
    pub stats: LocalProxyStats,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSocksInfo {
    pub id: u64,
    pub node_id: String,
    pub node_name: String,
    pub bind_host: String,
    pub bind_port: u16,
    pub local_address: SocketAddr,
    pub stats: LocalProxyStats,
}

struct PortForwardEntry {
    info: PortForwardInfo,
    server: Arc<LocalForwardServer>,
    connector: Arc<dyn DirectTcpIpConnector>,
}

struct RemotePortForwardEntry {
    info: RemotePortForwardInfo,
    forward: RemoteForward,
    connection: Arc<SshConnection>,
}

struct LocalProxyEntry {
    info: LocalProxyInfo,
    server: Arc<LocalProxyServer>,
    connector: Arc<dyn DirectTcpIpConnector>,
}

struct RemoteSocksEntry {
    info: RemoteSocksInfo,
    forward: RemoteForward,
    server: Arc<LocalProxyServer>,
    connector: Arc<dyn DirectTcpIpConnector>,
}

#[derive(Default)]
pub struct PortForwardManager {
    next_id: AtomicU64,
    entries: Mutex<Vec<PortForwardEntry>>,
    remote_entries: Mutex<Vec<RemotePortForwardEntry>>,
    local_proxies: Mutex<Vec<LocalProxyEntry>>,
    remote_socks: Mutex<Vec<RemoteSocksEntry>>,
    cancel: CancellationToken,
}

impl PortForwardManager {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            entries: Mutex::new(Vec::new()),
            remote_entries: Mutex::new(Vec::new()),
            local_proxies: Mutex::new(Vec::new()),
            remote_socks: Mutex::new(Vec::new()),
            cancel: CancellationToken::new(),
        }
    }

    pub async fn start(
        &self,
        node_id: &str,
        node_name: &str,
        config: SshConfig,
        local_port: u16,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<PortForwardInfo, RuntimeError> {
        let target = TcpTarget::new(remote_host, remote_port)?;
        let connection = SshConnection::connect(&config, self.cancel.child_token()).await?;
        let connector: Arc<dyn DirectTcpIpConnector> = Arc::new(connection);
        let server = match LocalForwardServer::start(
            Arc::clone(&connector),
            LocalForwardConfig::loopback(local_port, target.clone()),
        )
        .await
        {
            Ok(server) => server,
            Err(error) => {
                let _ = connector.close().await;
                return Err(error.into());
            }
        };
        let info = PortForwardInfo {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            node_id: node_id.to_owned(),
            node_name: node_name.to_owned(),
            local_address: server.local_addr(),
            remote_host: target.host().to_owned(),
            remote_port: target.port(),
        };
        self.entries.lock().await.push(PortForwardEntry {
            info: info.clone(),
            server,
            connector,
        });
        Ok(info)
    }

    pub async fn list(&self) -> Vec<PortForwardInfo> {
        self.entries
            .lock()
            .await
            .iter()
            .map(|entry| entry.info.clone())
            .collect()
    }

    pub async fn start_remote(
        &self,
        config: SshConfig,
        node_id: &str,
        node_name: &str,
        bind_host: &str,
        bind_port: u16,
        target: TcpTarget,
    ) -> Result<RemotePortForwardInfo, RuntimeError> {
        let connection =
            Arc::new(SshConnection::connect(&config, self.cancel.child_token()).await?);
        let forward = match connection
            .open_remote_forward(
                bind_host,
                bind_port,
                target.clone(),
                self.cancel.child_token(),
            )
            .await
        {
            Ok(forward) => forward,
            Err(error) => {
                let _ = connection.close().await;
                return Err(error.into());
            }
        };
        let bound = forward.info();
        let info = RemotePortForwardInfo {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            node_id: node_id.to_owned(),
            node_name: node_name.to_owned(),
            bind_host: bound.bind_host.clone(),
            bind_port: bound.bind_port,
            local_host: target.host().to_owned(),
            local_port: target.port(),
        };
        self.remote_entries
            .lock()
            .await
            .push(RemotePortForwardEntry {
                info: info.clone(),
                forward,
                connection,
            });
        Ok(info)
    }

    pub async fn list_remote(&self) -> Vec<RemotePortForwardInfo> {
        self.remote_entries
            .lock()
            .await
            .iter()
            .map(|entry| entry.info.clone())
            .collect()
    }

    pub async fn start_local_proxy(
        &self,
        node_id: &str,
        node_name: &str,
        config: SshConfig,
        local_port: u16,
    ) -> Result<LocalProxyInfo, RuntimeError> {
        let connection = SshConnection::connect(&config, self.cancel.child_token()).await?;
        let connector: Arc<dyn DirectTcpIpConnector> = Arc::new(connection);
        let bind_addr = SocketAddr::from(([127, 0, 0, 1], local_port));
        let server = match LocalProxyServer::start(
            Arc::clone(&connector),
            LocalProxyConfig::new().with_bind_addr(bind_addr),
        )
        .await
        {
            Ok(server) => server,
            Err(error) => {
                let _ = connector.close().await;
                return Err(RuntimeError::InvalidArgument(format!(
                    "无法启动本地 SOCKS/HTTP 代理: {error}"
                )));
            }
        };
        let info = LocalProxyInfo {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            node_id: node_id.to_owned(),
            node_name: node_name.to_owned(),
            local_address: server.local_addr(),
            stats: server.stats(),
        };
        self.local_proxies.lock().await.push(LocalProxyEntry {
            info: info.clone(),
            server,
            connector,
        });
        Ok(info)
    }

    pub async fn list_local_proxies(&self) -> Vec<LocalProxyInfo> {
        self.local_proxies
            .lock()
            .await
            .iter()
            .map(|entry| {
                let mut info = entry.info.clone();
                info.stats = entry.server.stats();
                info
            })
            .collect()
    }

    pub async fn start_remote_socks(
        &self,
        config: SshConfig,
        node_id: &str,
        node_name: &str,
        bind_host: &str,
        bind_port: u16,
    ) -> Result<RemoteSocksInfo, RuntimeError> {
        let connection =
            Arc::new(SshConnection::connect(&config, self.cancel.child_token()).await?);
        let connector: Arc<dyn DirectTcpIpConnector> = connection.clone();
        let server = match LocalProxyServer::start(
            Arc::clone(&connector),
            LocalProxyConfig::new().with_bind_addr(SocketAddr::from(([127, 0, 0, 1], 0))),
        )
        .await
        {
            Ok(server) => server,
            Err(error) => {
                let _ = connector.close().await;
                return Err(RuntimeError::InvalidArgument(format!(
                    "无法启动远程 SOCKS 本地中继: {error}"
                )));
            }
        };
        let target = match TcpTarget::new("127.0.0.1", server.port()) {
            Ok(target) => target,
            Err(error) => {
                server.close().await;
                let _ = connector.close().await;
                return Err(error.into());
            }
        };
        let forward = match connection
            .open_remote_forward(bind_host, bind_port, target, self.cancel.child_token())
            .await
        {
            Ok(forward) => forward,
            Err(error) => {
                server.close().await;
                let _ = connector.close().await;
                return Err(error.into());
            }
        };
        let bound = forward.info();
        let info = RemoteSocksInfo {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            node_id: node_id.to_owned(),
            node_name: node_name.to_owned(),
            bind_host: bound.bind_host.clone(),
            bind_port: bound.bind_port,
            local_address: server.local_addr(),
            stats: server.stats(),
        };
        self.remote_socks.lock().await.push(RemoteSocksEntry {
            info: info.clone(),
            forward,
            server,
            connector,
        });
        Ok(info)
    }

    pub async fn list_remote_socks(&self) -> Vec<RemoteSocksInfo> {
        self.remote_socks
            .lock()
            .await
            .iter()
            .map(|entry| {
                let mut info = entry.info.clone();
                info.stats = entry.server.stats();
                info
            })
            .collect()
    }

    pub async fn stop(&self, id: u64) -> Result<bool, RuntimeError> {
        let local_entry = {
            let mut entries = self.entries.lock().await;
            entries
                .iter()
                .position(|entry| entry.info.id == id)
                .map(|index| entries.remove(index))
        };
        if let Some(entry) = local_entry {
            entry.server.close().await;
            let _ = entry.connector.close().await;
            return Ok(true);
        }
        let remote_entry = {
            let mut entries = self.remote_entries.lock().await;
            entries
                .iter()
                .position(|entry| entry.info.id == id)
                .map(|index| entries.remove(index))
        };
        let Some(entry) = remote_entry else {
            let local_proxy = {
                let mut entries = self.local_proxies.lock().await;
                entries
                    .iter()
                    .position(|entry| entry.info.id == id)
                    .map(|index| entries.remove(index))
            };
            if let Some(entry) = local_proxy {
                entry.server.close().await;
                let _ = entry.connector.close().await;
                return Ok(true);
            }
            let remote_socks = {
                let mut entries = self.remote_socks.lock().await;
                entries
                    .iter()
                    .position(|entry| entry.info.id == id)
                    .map(|index| entries.remove(index))
            };
            let Some(entry) = remote_socks else {
                return Ok(false);
            };
            let _ = entry.forward.close().await;
            entry.server.close().await;
            let _ = entry.connector.close().await;
            return Ok(true);
        };
        let _ = entry.forward.close().await;
        let _ = entry.connection.close().await;
        Ok(true)
    }

    pub async fn close_all(&self) {
        self.cancel.cancel();
        let entries = {
            let mut entries = self.entries.lock().await;
            std::mem::take(&mut *entries)
        };
        for entry in entries {
            entry.server.close().await;
            let _ = entry.connector.close().await;
        }
        let remote_entries = {
            let mut entries = self.remote_entries.lock().await;
            std::mem::take(&mut *entries)
        };
        for entry in remote_entries {
            let _ = entry.forward.close().await;
            let _ = entry.connection.close().await;
        }
        let local_proxies = {
            let mut entries = self.local_proxies.lock().await;
            std::mem::take(&mut *entries)
        };
        for entry in local_proxies {
            entry.server.close().await;
            let _ = entry.connector.close().await;
        }
        let remote_socks = {
            let mut entries = self.remote_socks.lock().await;
            std::mem::take(&mut *entries)
        };
        for entry in remote_socks {
            let _ = entry.forward.close().await;
            entry.server.close().await;
            let _ = entry.connector.close().await;
        }
    }
}

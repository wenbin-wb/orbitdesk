use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use orbit_transport::{
    DirectTcpIpConnector, LocalForwardConfig, LocalForwardServer, SshConfig, SshConnection,
    TcpTarget,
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

struct PortForwardEntry {
    info: PortForwardInfo,
    server: Arc<LocalForwardServer>,
    connector: Arc<dyn DirectTcpIpConnector>,
}

#[derive(Default)]
pub struct PortForwardManager {
    next_id: AtomicU64,
    entries: Mutex<Vec<PortForwardEntry>>,
    cancel: CancellationToken,
}

impl PortForwardManager {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            entries: Mutex::new(Vec::new()),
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

    pub async fn stop(&self, id: u64) -> Result<bool, RuntimeError> {
        let entry = {
            let mut entries = self.entries.lock().await;
            entries
                .iter()
                .position(|entry| entry.info.id == id)
                .map(|index| entries.remove(index))
        };
        let Some(entry) = entry else {
            return Ok(false);
        };
        entry.server.close().await;
        let _ = entry.connector.close().await;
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
    }
}

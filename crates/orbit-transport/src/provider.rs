use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use orbit_platform::browser_manager::{BrowserMachine, TunnelProvider, TunnelStateEvent};
use tokio::sync::{Mutex, broadcast};
use tokio_util::sync::CancellationToken;

use crate::connector::DirectTcpIpConnector;
use crate::error::TransportError;
use crate::socks::{SocksConfig, SocksServer};
use crate::ssh::SshConnectorFactory;

const CONNECTION_MONITOR_INTERVAL: Duration = Duration::from_millis(250);

pub struct SshSocksSession {
    server: Arc<SocksServer>,
    connector: Arc<dyn DirectTcpIpConnector>,
}

impl fmt::Debug for SshSocksSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SshSocksSession")
            .field("port", &self.server.port())
            .finish_non_exhaustive()
    }
}

impl SshSocksSession {
    pub async fn start(
        connector: Arc<dyn DirectTcpIpConnector>,
        config: SocksConfig,
    ) -> Result<Self, TransportError> {
        let server = SocksServer::start(Arc::clone(&connector), config).await?;
        Ok(Self { server, connector })
    }

    pub fn port(&self) -> u16 {
        self.server.port()
    }

    pub fn connector(&self) -> &Arc<dyn DirectTcpIpConnector> {
        &self.connector
    }

    pub async fn close(&self) -> Result<(), TransportError> {
        self.server.close().await;
        self.connector.close().await
    }
}

struct ProviderSession {
    session: SshSocksSession,
    monitor_cancel: CancellationToken,
    closed: AtomicBool,
}

struct ProviderInner {
    factory: Arc<dyn SshConnectorFactory>,
    socks_config: SocksConfig,
    sessions: Mutex<HashMap<String, Arc<ProviderSession>>>,
    events: broadcast::Sender<TunnelStateEvent>,
}

#[derive(Clone)]
pub struct SshTunnelProvider {
    inner: Arc<ProviderInner>,
}

impl fmt::Debug for SshTunnelProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SshTunnelProvider")
            .field("socks_config", &self.inner.socks_config)
            .finish_non_exhaustive()
    }
}

impl SshTunnelProvider {
    pub fn new(factory: Arc<dyn SshConnectorFactory>, socks_config: SocksConfig) -> Self {
        let (events, _) = broadcast::channel(32);
        Self {
            inner: Arc::new(ProviderInner {
                factory,
                socks_config,
                sessions: Mutex::new(HashMap::new()),
                events,
            }),
        }
    }

    fn emit(&self, tunnel_id: &str, status: &str, error: &str) {
        let _ = self.inner.events.send(TunnelStateEvent {
            tunnel_id: tunnel_id.to_owned(),
            status: status.to_owned(),
            error: error.to_owned(),
        });
    }

    async fn open_inner(&self, machine: &BrowserMachine, tunnel_id: &str) -> Result<u16, String> {
        if tunnel_id.trim().is_empty() || !tunnel_id.starts_with(orbit_platform::TUNNEL_PREFIX) {
            return Err(format!(
                "{}: tunnel id must start with {}",
                TransportError::InvalidTarget.code(),
                orbit_platform::TUNNEL_PREFIX
            ));
        }
        if machine.id.trim().is_empty() {
            return Err(format!(
                "{}: missing machine id",
                TransportError::InvalidTarget.code()
            ));
        }
        if !machine.online {
            return Err("节点当前离线，无法建立 SSH SOCKS 隧道".to_owned());
        }

        let previous = self.inner.sessions.lock().await.remove(tunnel_id);
        if let Some(previous) = previous {
            self.shutdown_session(previous).await;
        }

        let cancel = CancellationToken::new();
        let connector = self
            .inner
            .factory
            .connect(&machine.id, cancel.clone())
            .await
            .map_err(format_transport_error)?;
        let cleanup_connector = Arc::clone(&connector);
        let session = match SshSocksSession::start(connector, self.inner.socks_config).await {
            Ok(session) => session,
            Err(error) => {
                let _ = cleanup_connector.close().await;
                return Err(format_transport_error(error));
            }
        };
        let port = session.port();
        let monitor_cancel = CancellationToken::new();
        let entry = Arc::new(ProviderSession {
            session,
            monitor_cancel: monitor_cancel.clone(),
            closed: AtomicBool::new(false),
        });
        {
            let mut sessions = self.inner.sessions.lock().await;
            if let Some(previous) = sessions.insert(tunnel_id.to_owned(), Arc::clone(&entry)) {
                drop(sessions);
                self.shutdown_session(previous).await;
            }
        }
        self.monitor_session(tunnel_id.to_owned(), Arc::clone(&entry), monitor_cancel);
        self.emit(tunnel_id, "running", "");
        Ok(port)
    }

    fn monitor_session(
        &self,
        tunnel_id: String,
        entry: Arc<ProviderSession>,
        cancel: CancellationToken,
    ) {
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(CONNECTION_MONITOR_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            interval.tick().await;
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = interval.tick() => {
                        if entry.closed.load(Ordering::SeqCst) {
                            break;
                        }
                        if entry.session.connector().is_closed().await {
                            let Some(inner) = weak.upgrade() else { break };
                            fail_session(&inner, &tunnel_id, &entry).await;
                            break;
                        }
                    }
                }
            }
        });
    }

    async fn shutdown_session(&self, session: Arc<ProviderSession>) {
        if session.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        session.monitor_cancel.cancel();
        let _ = session.session.close().await;
    }
}

async fn fail_session(inner: &ProviderInner, tunnel_id: &str, entry: &Arc<ProviderSession>) {
    if entry.closed.swap(true, Ordering::SeqCst) {
        return;
    }
    inner.sessions.lock().await.remove(tunnel_id);
    entry.monitor_cancel.cancel();
    let _ = entry.session.close().await;
    let _ = inner.events.send(TunnelStateEvent {
        tunnel_id: tunnel_id.to_owned(),
        status: "error".to_owned(),
        error: format!("{}: SSH 连接已断开", TransportError::Closed.code()),
    });
}

fn format_transport_error(error: TransportError) -> String {
    format!("{}: {error}", error.code())
}

#[async_trait]
impl TunnelProvider for SshTunnelProvider {
    async fn open_socks(&self, machine: &BrowserMachine, tunnel_id: &str) -> Result<u16, String> {
        match self.open_inner(machine, tunnel_id).await {
            Ok(port) => Ok(port),
            Err(error) => {
                self.emit(tunnel_id, "error", &error);
                Err(error)
            }
        }
    }

    async fn close(&self, tunnel_id: &str) -> Result<(), String> {
        let session = self.inner.sessions.lock().await.remove(tunnel_id);
        let Some(session) = session else {
            return Ok(());
        };
        if session.closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        session.monitor_cancel.cancel();
        session
            .session
            .close()
            .await
            .map_err(format_transport_error)?;
        self.emit(tunnel_id, "closed", "");
        Ok(())
    }

    fn subscribe(&self) -> Option<broadcast::Receiver<TunnelStateEvent>> {
        Some(self.inner.events.subscribe())
    }
}

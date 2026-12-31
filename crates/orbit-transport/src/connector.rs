use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::sync::CancellationToken;

use crate::error::TransportError;
use crate::target::TcpTarget;

pub trait TunnelStream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T> TunnelStream for T where T: AsyncRead + AsyncWrite + Unpin + Send {}

#[async_trait]
pub trait DirectTcpIpConnector: Send + Sync {
    async fn open_tcpip(
        &self,
        target: &TcpTarget,
        cancel: CancellationToken,
    ) -> Result<Box<dyn TunnelStream>, TransportError>;

    async fn is_closed(&self) -> bool;

    async fn close(&self) -> Result<(), TransportError>;
}

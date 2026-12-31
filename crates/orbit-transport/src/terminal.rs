use std::fmt;
use std::sync::Arc;

use bytes::Bytes;
use russh::client;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::TransportError;

const EVENT_BUFFER: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

impl TerminalSize {
    pub fn new(cols: u16, rows: u16) -> Result<Self, TransportError> {
        if cols == 0 || rows == 0 {
            return Err(TransportError::InvalidTarget);
        }
        Ok(Self { cols, rows })
    }
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self { cols: 80, rows: 24 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Data(Vec<u8>),
    ExtendedData { ext: u32, data: Vec<u8> },
    ExitStatus(u32),
    Closed,
}

pub struct SshShellSession {
    events: mpsc::Receiver<TerminalEvent>,
    writer: Arc<ChannelWriteHalf<client::Msg>>,
    cancel: CancellationToken,
}

impl fmt::Debug for SshShellSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SshShellSession")
            .field("closed", &self.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl SshShellSession {
    pub(crate) fn start(
        mut reader: ChannelReadHalf,
        writer: Arc<ChannelWriteHalf<client::Msg>>,
        cancel: CancellationToken,
    ) -> Self {
        let (event_tx, events) = mpsc::channel(EVENT_BUFFER);
        let monitor_cancel = cancel.clone();
        tokio::spawn(async move {
            loop {
                let message = tokio::select! {
                    _ = monitor_cancel.cancelled() => break,
                    message = reader.wait() => message,
                };
                let event = match message {
                    Some(ChannelMsg::Data { data }) => TerminalEvent::Data(data.to_vec()),
                    Some(ChannelMsg::ExtendedData { data, ext }) => TerminalEvent::ExtendedData {
                        ext,
                        data: data.to_vec(),
                    },
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        TerminalEvent::ExitStatus(exit_status)
                    }
                    Some(ChannelMsg::Eof | ChannelMsg::Close) | None => break,
                    Some(_) => continue,
                };
                if event_tx.send(event).await.is_err() {
                    break;
                }
            }
            let _ = event_tx.send(TerminalEvent::Closed).await;
        });
        Self {
            events,
            writer,
            cancel,
        }
    }

    pub async fn next_event(&mut self) -> Option<TerminalEvent> {
        self.events.recv().await
    }

    pub async fn send_input(&self, data: &[u8]) -> Result<(), TransportError> {
        if self.cancel.is_cancelled() {
            return Err(TransportError::Closed);
        }
        self.writer
            .data_bytes(Bytes::copy_from_slice(data))
            .await
            .map_err(TransportError::from)
    }

    pub async fn resize(&self, size: TerminalSize) -> Result<(), TransportError> {
        if self.cancel.is_cancelled() {
            return Err(TransportError::Closed);
        }
        self.writer
            .window_change(u32::from(size.cols), u32::from(size.rows), 0, 0)
            .await
            .map_err(TransportError::from)
    }

    pub async fn close(&self) -> Result<(), TransportError> {
        self.cancel.cancel();
        self.writer.close().await.map_err(TransportError::from)
    }
}

impl Drop for SshShellSession {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

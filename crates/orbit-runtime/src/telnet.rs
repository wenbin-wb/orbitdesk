//! Runtime-facing interactive Telnet sessions with bounded event delivery.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use orbit_transport::{
    MAX_TELNET_DIMENSION, TelnetClient, TelnetConfig, TelnetEvent, TransportError,
};
use tokio::sync::{Notify, mpsc as tokio_mpsc};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize as _;

use crate::browser::browser_runtime;
use crate::error::RuntimeError;

pub const DEFAULT_TELNET_TERMINAL_TYPE: &str = "xterm-256color";
pub const DEFAULT_TELNET_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_TELNET_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_TELNET_MAX_BUFFER_BYTES: usize = orbit_transport::DEFAULT_TELNET_MAX_BUFFER_BYTES;
pub const MAX_TELNET_SESSION_BUFFER_BYTES: usize = orbit_transport::MAX_TELNET_BUFFER_BYTES;
pub const TELNET_COMMAND_QUEUE_CAPACITY: usize = 64;
pub const MAX_TELNET_SESSION_EVENTS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelnetRuntimeConfig {
    pub host: String,
    pub port: u16,
    pub terminal_type: String,
    pub cols: u16,
    pub rows: u16,
    pub connect_timeout: Duration,
    pub idle_timeout: Duration,
    /// Bounds each data event and the total queued output bytes.
    pub max_buffer_bytes: usize,
}

impl Default for TelnetRuntimeConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 23,
            terminal_type: DEFAULT_TELNET_TERMINAL_TYPE.to_owned(),
            cols: 80,
            rows: 24,
            connect_timeout: DEFAULT_TELNET_CONNECT_TIMEOUT,
            idle_timeout: DEFAULT_TELNET_IDLE_TIMEOUT,
            max_buffer_bytes: DEFAULT_TELNET_MAX_BUFFER_BYTES,
        }
    }
}

impl TelnetRuntimeConfig {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            ..Self::default()
        }
    }

    pub fn with_terminal_type(mut self, terminal_type: impl Into<String>) -> Self {
        self.terminal_type = terminal_type.into();
        self
    }

    pub fn with_size(mut self, cols: u16, rows: u16) -> Self {
        self.cols = cols;
        self.rows = rows;
        self
    }

    pub fn with_timeouts(mut self, connect_timeout: Duration, idle_timeout: Duration) -> Self {
        self.connect_timeout = connect_timeout;
        self.idle_timeout = idle_timeout;
        self
    }

    pub fn with_max_buffer_bytes(mut self, max_buffer_bytes: usize) -> Self {
        self.max_buffer_bytes = max_buffer_bytes;
        self
    }

    pub fn validate(&self) -> Result<(), RuntimeError> {
        self.validate_with_size(self.cols, self.rows)
    }

    fn validate_with_size(&self, cols: u16, rows: u16) -> Result<(), RuntimeError> {
        if self.host.is_empty() || self.host != self.host.trim() {
            return Err(telnet_config_error("Telnet 主机不能为空或包含首尾空白"));
        }
        if self.max_buffer_bytes == 0 || self.max_buffer_bytes > MAX_TELNET_SESSION_BUFFER_BYTES {
            return Err(telnet_config_error(format!(
                "Telnet 缓冲区大小必须在 1 到 {MAX_TELNET_SESSION_BUFFER_BYTES} 字节之间"
            )));
        }
        let config = TelnetConfig::new(self.host.clone(), self.port)
            .with_terminal_type(self.terminal_type.clone())
            .with_size(cols, rows)
            .with_timeouts(self.connect_timeout, self.idle_timeout)
            .with_max_buffer_bytes(self.max_buffer_bytes);
        config.validate().map_err(RuntimeError::Transport)
    }

    fn to_transport_config(
        &self,
        cols: u16,
        rows: u16,
        cancel: CancellationToken,
    ) -> Result<TelnetConfig, RuntimeError> {
        self.validate_with_size(cols, rows)?;
        Ok(TelnetConfig::new(self.host.trim().to_owned(), self.port)
            .with_terminal_type(self.terminal_type.clone())
            .with_size(cols, rows)
            .with_timeouts(self.connect_timeout, self.idle_timeout)
            .with_max_buffer_bytes(self.max_buffer_bytes)
            .with_cancel(cancel))
    }
}

fn telnet_config_error(message: impl Into<String>) -> RuntimeError {
    RuntimeError::Transport(TransportError::TelnetInvalidConfig(message.into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelnetSessionEvent {
    Connected,
    Data(Vec<u8>),
    Exited(Option<u32>),
    Closed,
    Error(String),
}

struct SensitiveInput(Vec<u8>);

impl Drop for SensitiveInput {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

enum TelnetCommand {
    Input(SensitiveInput),
    Resize { cols: u16, rows: u16 },
    Close,
}

struct TelnetQueueState {
    events: VecDeque<TelnetSessionEvent>,
    queued_data_bytes: usize,
}

struct TelnetEventQueue {
    state: Mutex<TelnetQueueState>,
    max_event_bytes: usize,
    max_output_bytes: usize,
    notify: Notify,
}

impl TelnetEventQueue {
    fn new(max_buffer_bytes: usize) -> Self {
        Self {
            state: Mutex::new(TelnetQueueState {
                events: VecDeque::new(),
                queued_data_bytes: 0,
            }),
            max_event_bytes: max_buffer_bytes.max(1),
            max_output_bytes: max_buffer_bytes.max(1),
            notify: Notify::new(),
        }
    }

    fn push_control(&self, event: TelnetSessionEvent) {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .events
            .push_back(event);
    }

    fn try_recv(&self) -> Option<TelnetSessionEvent> {
        let event = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let event = state.events.pop_front()?;
            if let TelnetSessionEvent::Data(data) = &event {
                state.queued_data_bytes = state.queued_data_bytes.saturating_sub(data.len());
            }
            event
        };
        self.notify.notify_one();
        Some(event)
    }

    async fn push_data(&self, data: Vec<u8>, cancel: &CancellationToken) -> bool {
        if data.is_empty() {
            return true;
        }
        let mut pending = split_data_chunks(data, self.max_event_bytes);
        while let Some(chunk) = pending.front() {
            if cancel.is_cancelled() {
                return false;
            }
            let chunk_len = chunk.len();
            let notified = self.notify.notified();
            let mut queued = false;
            {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if state
                    .events
                    .back()
                    .and_then(|event| match event {
                        TelnetSessionEvent::Data(existing) => Some(existing.len()),
                        _ => None,
                    })
                    .is_some_and(|existing_len| {
                        existing_len.saturating_add(chunk_len) <= self.max_event_bytes
                            && state.queued_data_bytes.saturating_add(chunk_len)
                                <= self.max_output_bytes
                    })
                {
                    let chunk = pending
                        .pop_front()
                        .expect("front chunk must remain present");
                    if let Some(TelnetSessionEvent::Data(existing)) = state.events.back_mut() {
                        existing.extend_from_slice(&chunk);
                        state.queued_data_bytes =
                            state.queued_data_bytes.saturating_add(chunk.len());
                        queued = true;
                    }
                } else if state.events.len() < MAX_TELNET_SESSION_EVENTS
                    && state.queued_data_bytes.saturating_add(chunk_len) <= self.max_output_bytes
                {
                    let chunk = pending
                        .pop_front()
                        .expect("front chunk must remain present");
                    state.queued_data_bytes = state.queued_data_bytes.saturating_add(chunk.len());
                    state.events.push_back(TelnetSessionEvent::Data(chunk));
                    queued = true;
                }
            }
            if queued {
                if pending.is_empty() {
                    return true;
                }
                continue;
            }
            tokio::select! {
                _ = cancel.cancelled() => return false,
                _ = notified => {}
            }
        }
        true
    }
}

fn split_data_chunks(mut data: Vec<u8>, max_event_bytes: usize) -> VecDeque<Vec<u8>> {
    let mut chunks = VecDeque::new();
    while data.len() > max_event_bytes {
        let tail = data.split_off(max_event_bytes);
        chunks.push_back(data);
        data = tail;
    }
    if !data.is_empty() {
        chunks.push_back(data);
    }
    chunks
}

pub struct TelnetSession {
    commands: tokio_mpsc::Sender<TelnetCommand>,
    events: Arc<TelnetEventQueue>,
    closed: Arc<AtomicBool>,
    cancel: CancellationToken,
    max_buffer_bytes: usize,
}

impl fmt::Debug for TelnetSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TelnetSession")
            .field("closed", &self.is_closed())
            .field("max_buffer_bytes", &self.max_buffer_bytes)
            .finish_non_exhaustive()
    }
}

impl TelnetSession {
    pub fn send_input(&self, data: impl Into<Vec<u8>>) -> bool {
        self.enqueue_input(data.into())
    }

    pub fn send_bytes(&self, data: &[u8]) -> bool {
        self.enqueue_input(data.to_vec())
    }

    fn enqueue_input(&self, mut data: Vec<u8>) -> bool {
        if self.is_closed() || data.len() > self.max_buffer_bytes {
            data.zeroize();
            return false;
        }
        self.commands
            .try_send(TelnetCommand::Input(SensitiveInput(data)))
            .is_ok()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        if self.is_closed()
            || cols == 0
            || rows == 0
            || cols > MAX_TELNET_DIMENSION
            || rows > MAX_TELNET_DIMENSION
        {
            return false;
        }
        self.commands
            .try_send(TelnetCommand::Resize { cols, rows })
            .is_ok()
    }

    pub fn close(&self) {
        self.cancel.cancel();
        if !self.closed.swap(true, Ordering::SeqCst) {
            let _ = self.commands.try_send(TelnetCommand::Close);
        }
    }

    pub fn try_recv(&self) -> Option<TelnetSessionEvent> {
        let event = self.events.try_recv()?;
        if matches!(event, TelnetSessionEvent::Closed) {
            self.closed.store(true, Ordering::SeqCst);
        }
        Some(event)
    }

    pub fn drain(&self) -> Vec<TelnetSessionEvent> {
        std::iter::from_fn(|| self.try_recv()).collect()
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

impl Drop for TelnetSession {
    fn drop(&mut self) {
        self.close();
    }
}

enum TelnetStartup {
    Deferred(TelnetConfig),
    Connected(Box<TelnetClient>),
}

/// Starts a background Telnet session; `cols` and `rows` override the config size.
pub fn start_telnet_session(
    config: TelnetRuntimeConfig,
    cols: u16,
    rows: u16,
) -> Result<TelnetSession, RuntimeError> {
    let cancel = CancellationToken::new();
    let transport = config.to_transport_config(cols, rows, cancel.clone())?;
    let runtime = browser_runtime()?;
    let (commands, command_receiver) = tokio_mpsc::channel(TELNET_COMMAND_QUEUE_CAPACITY);
    let events = Arc::new(TelnetEventQueue::new(config.max_buffer_bytes));
    let closed = Arc::new(AtomicBool::new(false));
    let task_events = Arc::clone(&events);
    let task_closed = Arc::clone(&closed);
    let task_cancel = cancel.clone();
    runtime.spawn(async move {
        run_telnet_session(
            TelnetStartup::Deferred(transport),
            command_receiver,
            task_events,
            task_cancel,
            task_closed,
        )
        .await;
    });
    Ok(TelnetSession {
        commands,
        events,
        closed,
        cancel,
        max_buffer_bytes: config.max_buffer_bytes,
    })
}

/// Connects before returning the session; useful for synchronous callers. The
/// `cols` and `rows` arguments override the config size.
pub fn start_telnet_session_blocking(
    config: TelnetRuntimeConfig,
    cols: u16,
    rows: u16,
) -> Result<TelnetSession, RuntimeError> {
    let cancel = CancellationToken::new();
    let transport = config.to_transport_config(cols, rows, cancel.clone())?;
    let client = connect_telnet_blocking(transport)?;
    let runtime = browser_runtime()?;
    let (commands, command_receiver) = tokio_mpsc::channel(TELNET_COMMAND_QUEUE_CAPACITY);
    let events = Arc::new(TelnetEventQueue::new(config.max_buffer_bytes));
    let closed = Arc::new(AtomicBool::new(false));
    let task_events = Arc::clone(&events);
    let task_closed = Arc::clone(&closed);
    let task_cancel = cancel.clone();
    runtime.spawn(async move {
        run_telnet_session(
            TelnetStartup::Connected(Box::new(client)),
            command_receiver,
            task_events,
            task_cancel,
            task_closed,
        )
        .await;
    });
    Ok(TelnetSession {
        commands,
        events,
        closed,
        cancel,
        max_buffer_bytes: config.max_buffer_bytes,
    })
}

fn connect_telnet_blocking(config: TelnetConfig) -> Result<TelnetClient, RuntimeError> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    browser_runtime()?.spawn(async move {
        let result = TelnetClient::connect(config).await;
        let _ = sender.send(result);
    });
    match receiver.recv() {
        Ok(Ok(client)) => Ok(client),
        Ok(Err(error)) => Err(RuntimeError::Transport(error)),
        Err(_) => Err(RuntimeError::Internal(
            "Telnet 连接后台任务意外终止".to_owned(),
        )),
    }
}

async fn run_telnet_session(
    startup: TelnetStartup,
    mut commands: tokio_mpsc::Receiver<TelnetCommand>,
    events: Arc<TelnetEventQueue>,
    cancel: CancellationToken,
    closed: Arc<AtomicBool>,
) {
    let mut client = match startup {
        TelnetStartup::Connected(client) => *client,
        TelnetStartup::Deferred(config) => match TelnetClient::connect(config).await {
            Ok(client) => client,
            Err(error) => {
                finish_telnet_failure(error, &events, &closed);
                return;
            }
        },
    };
    events.push_control(TelnetSessionEvent::Connected);
    let outcome = run_telnet_loop(&mut client, &mut commands, &events, &cancel).await;
    client.close();
    match outcome {
        TelnetLoopOutcome::PeerClosed => {
            events.push_control(TelnetSessionEvent::Exited(None));
        }
        TelnetLoopOutcome::LocalClosed => {}
        TelnetLoopOutcome::Error(error) => {
            events.push_control(TelnetSessionEvent::Error(telnet_error_message(&error)));
        }
    }
    closed.store(true, Ordering::SeqCst);
    events.push_control(TelnetSessionEvent::Closed);
}

fn finish_telnet_failure(error: TransportError, events: &TelnetEventQueue, closed: &AtomicBool) {
    if !matches!(error, TransportError::Cancelled | TransportError::Closed) {
        events.push_control(TelnetSessionEvent::Error(telnet_error_message(&error)));
    }
    closed.store(true, Ordering::SeqCst);
    events.push_control(TelnetSessionEvent::Closed);
}

enum TelnetLoopOutcome {
    PeerClosed,
    LocalClosed,
    Error(TransportError),
}

async fn run_telnet_loop(
    client: &mut TelnetClient,
    commands: &mut tokio_mpsc::Receiver<TelnetCommand>,
    events: &TelnetEventQueue,
    cancel: &CancellationToken,
) -> TelnetLoopOutcome {
    loop {
        if cancel.is_cancelled() {
            return TelnetLoopOutcome::LocalClosed;
        }
        tokio::select! {
            _ = cancel.cancelled() => return TelnetLoopOutcome::LocalClosed,
            command = commands.recv() => match command {
                Some(TelnetCommand::Input(input)) => {
                    let result = client.send_bytes(&input.0).await;
                    drop(input);
                    match result {
                        Ok(_) => {}
                        Err(TransportError::Cancelled | TransportError::Closed) => {
                            return TelnetLoopOutcome::LocalClosed;
                        }
                        Err(error) => return TelnetLoopOutcome::Error(error),
                    }
                }
                Some(TelnetCommand::Resize { cols, rows }) => match client.resize(cols, rows).await {
                    Ok(()) => {}
                    Err(TransportError::Cancelled | TransportError::Closed) => {
                        return TelnetLoopOutcome::LocalClosed;
                    }
                    Err(error) => return TelnetLoopOutcome::Error(error),
                },
                Some(TelnetCommand::Close) | None => return TelnetLoopOutcome::LocalClosed,
            },
            event = client.next_event() => match event {
                Ok(Some(TelnetEvent::Data(data))) => {
                    if !events.push_data(data, cancel).await {
                        return TelnetLoopOutcome::LocalClosed;
                    }
                }
                Ok(Some(TelnetEvent::Closed)) | Ok(None) => {
                    return TelnetLoopOutcome::PeerClosed;
                }
                Ok(Some(
                    TelnetEvent::WindowSize { .. }
                    | TelnetEvent::PeerEcho(_)
                    | TelnetEvent::Subnegotiation { .. },
                )) => {}
                Err(TransportError::Cancelled | TransportError::Closed) => {
                    return TelnetLoopOutcome::LocalClosed;
                }
                Err(error) => return TelnetLoopOutcome::Error(error),
            },
        }
    }
}

fn telnet_error_message(error: &TransportError) -> String {
    let detail = match error {
        TransportError::TelnetTimeout => "Telnet 操作超时",
        TransportError::TelnetBufferLimit => "Telnet 缓冲区超过大小上限",
        TransportError::TelnetProtocol(_) => "Telnet 协议错误",
        TransportError::TelnetInvalidConfig(_) => "Telnet 配置无效",
        TransportError::TelnetIo(_) => "Telnet 网络 I/O 错误",
        TransportError::Cancelled => "Telnet 操作已取消",
        TransportError::Closed => "Telnet 连接已关闭",
        _ => "Telnet 会话错误",
    };
    format!("{}: {detail}", error.code())
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::net::SocketAddr;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use orbit_domain::{MachineInput, MachineProtocol, MachineStatus, SecretString};
    use orbit_transport::{
        MAX_TELNET_BUFFER_BYTES, TELNET_OPT_ECHO, TELNET_OPT_NAWS, TELNET_OPT_SGA, TELNET_OPT_TTYPE,
    };
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::task::JoinSet;
    use tokio::time::sleep;

    use super::*;
    use crate::runtime::{NativeRuntime, RuntimePaths};

    const IAC: u8 = 255;
    const SE: u8 = 240;
    const SB: u8 = 250;
    const WILL: u8 = 251;
    const WONT: u8 = 252;
    const DO: u8 = 253;
    const DONT: u8 = 254;
    const TTYPE_IS: u8 = 0;
    const TTYPE_SEND: u8 = 1;

    #[derive(Clone)]
    struct MockTelnetBehavior {
        fragment_handshake: bool,
        send_banner: bool,
        echo_input: bool,
        protocol_error_after_input: bool,
        close_after_input: bool,
        silent_after_connect: bool,
    }

    impl Default for MockTelnetBehavior {
        fn default() -> Self {
            Self {
                fragment_handshake: false,
                send_banner: true,
                echo_input: false,
                protocol_error_after_input: false,
                close_after_input: false,
                silent_after_connect: false,
            }
        }
    }

    #[derive(Debug, Default)]
    struct MockTelnetState {
        connected: bool,
        negotiation: Vec<(u8, u8)>,
        terminal_type: Option<String>,
        naws: Vec<(u16, u16)>,
        input: Vec<u8>,
        client_closed: bool,
    }

    struct MockTelnetServer {
        address: SocketAddr,
        state: Arc<Mutex<MockTelnetState>>,
        cancel: CancellationToken,
    }

    impl Drop for MockTelnetServer {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    impl MockTelnetServer {
        async fn start(behavior: MockTelnetBehavior) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind mock telnet");
            let address = listener.local_addr().expect("mock telnet address");
            let state = Arc::new(Mutex::new(MockTelnetState::default()));
            let cancel = CancellationToken::new();
            let shutdown = cancel.clone();
            let task_state = Arc::clone(&state);
            tokio::spawn(async move {
                let mut tasks = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                        accepted = listener.accept() => match accepted {
                            Ok((socket, _)) => {
                                let state = Arc::clone(&task_state);
                                let behavior = behavior.clone();
                                tasks.spawn(async move {
                                    let _ = handle_telnet_connection(socket, state, behavior).await;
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
                state,
                cancel,
            }
        }
    }

    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    enum ClientParserState {
        #[default]
        Data,
        Iac,
        Will,
        Wont,
        Do,
        Dont,
        SubnegotiationOption,
        SubnegotiationData,
        SubnegotiationIac,
    }

    struct ClientParser {
        state: ClientParserState,
        option: u8,
        payload: Vec<u8>,
    }

    impl Default for ClientParser {
        fn default() -> Self {
            Self {
                state: ClientParserState::Data,
                option: 0,
                payload: Vec::new(),
            }
        }
    }

    struct ClientFeed {
        data: Vec<u8>,
        saw_will_ttype: bool,
    }

    impl ClientParser {
        fn feed(&mut self, bytes: &[u8], state: &mut MockTelnetState) -> ClientFeed {
            let mut data = Vec::new();
            let mut saw_will_ttype = false;
            for &byte in bytes {
                match self.state {
                    ClientParserState::Data => {
                        if byte == IAC {
                            self.state = ClientParserState::Iac;
                        } else {
                            data.push(byte);
                        }
                    }
                    ClientParserState::Iac => match byte {
                        IAC => {
                            data.push(IAC);
                            self.state = ClientParserState::Data;
                        }
                        WILL => self.state = ClientParserState::Will,
                        WONT => self.state = ClientParserState::Wont,
                        DO => self.state = ClientParserState::Do,
                        DONT => self.state = ClientParserState::Dont,
                        SB => self.state = ClientParserState::SubnegotiationOption,
                        _ => self.state = ClientParserState::Data,
                    },
                    ClientParserState::Will
                    | ClientParserState::Wont
                    | ClientParserState::Do
                    | ClientParserState::Dont => {
                        let command = match self.state {
                            ClientParserState::Will => WILL,
                            ClientParserState::Wont => WONT,
                            ClientParserState::Do => DO,
                            ClientParserState::Dont => DONT,
                            _ => unreachable!(),
                        };
                        state.negotiation.push((command, byte));
                        if command == WILL && byte == TELNET_OPT_TTYPE {
                            saw_will_ttype = true;
                        }
                        self.state = ClientParserState::Data;
                    }
                    ClientParserState::SubnegotiationOption => {
                        self.option = byte;
                        self.payload.clear();
                        self.state = ClientParserState::SubnegotiationData;
                    }
                    ClientParserState::SubnegotiationData => {
                        if byte == IAC {
                            self.state = ClientParserState::SubnegotiationIac;
                        } else {
                            self.payload.push(byte);
                        }
                    }
                    ClientParserState::SubnegotiationIac => match byte {
                        SE => {
                            self.finish_subnegotiation(state);
                            self.state = ClientParserState::Data;
                        }
                        IAC => {
                            self.payload.push(IAC);
                            self.state = ClientParserState::SubnegotiationData;
                        }
                        _ => self.state = ClientParserState::Data,
                    },
                }
            }
            if !data.is_empty() {
                state.input.extend_from_slice(&data);
            }
            ClientFeed {
                data,
                saw_will_ttype,
            }
        }

        fn finish_subnegotiation(&mut self, state: &mut MockTelnetState) {
            match self.option {
                TELNET_OPT_NAWS if self.payload.len() == 4 => {
                    let cols = u16::from_be_bytes([self.payload[0], self.payload[1]]);
                    let rows = u16::from_be_bytes([self.payload[2], self.payload[3]]);
                    state.naws.push((cols, rows));
                }
                TELNET_OPT_TTYPE if self.payload.first() == Some(&TTYPE_IS) => {
                    state.terminal_type =
                        Some(String::from_utf8_lossy(&self.payload[1..]).into_owned());
                }
                _ => {}
            }
        }
    }

    async fn write_bytes(socket: &mut TcpStream, bytes: &[u8]) -> io::Result<()> {
        socket.write_all(bytes).await
    }

    async fn handle_telnet_connection(
        mut socket: TcpStream,
        state: Arc<Mutex<MockTelnetState>>,
        behavior: MockTelnetBehavior,
    ) -> io::Result<()> {
        state.lock().expect("state").connected = true;
        if behavior.silent_after_connect {
            let mut buffer = [0_u8; 256];
            loop {
                if socket.read(&mut buffer).await? == 0 {
                    break;
                }
            }
            state.lock().expect("state").client_closed = true;
            return Ok(());
        }
        let handshake: &[&[u8]] = &[
            &[IAC],
            &[WILL, TELNET_OPT_ECHO, IAC],
            &[WILL, TELNET_OPT_SGA],
            &[IAC, DO],
            &[TELNET_OPT_TTYPE, IAC],
            &[DO, TELNET_OPT_NAWS],
        ];
        if behavior.fragment_handshake {
            for chunk in handshake {
                write_bytes(&mut socket, chunk).await?;
                sleep(Duration::from_millis(4)).await;
            }
        } else {
            let combined: Vec<u8> = handshake
                .iter()
                .flat_map(|chunk| chunk.iter())
                .copied()
                .collect();
            write_bytes(&mut socket, &combined).await?;
        }
        if behavior.send_banner {
            if behavior.fragment_handshake {
                write_bytes(&mut socket, b"welcome-").await?;
                sleep(Duration::from_millis(4)).await;
                write_bytes(&mut socket, &[IAC, IAC]).await?;
                sleep(Duration::from_millis(4)).await;
                write_bytes(&mut socket, b"world\r\n").await?;
            } else {
                write_bytes(&mut socket, b"welcome-literal\r\n").await?;
            }
        }

        let mut parser = ClientParser::default();
        let mut ttype_requested = false;
        let mut protocol_error_sent = false;
        let mut buffer = [0_u8; 1024];
        loop {
            let read = socket.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            let feed = parser.feed(&buffer[..read], &mut state.lock().expect("state"));
            if feed.saw_will_ttype && !ttype_requested {
                ttype_requested = true;
                if write_bytes(
                    &mut socket,
                    &[IAC, SB, TELNET_OPT_TTYPE, TTYPE_SEND, IAC, SE],
                )
                .await
                .is_err()
                {
                    break;
                }
            }
            if behavior.echo_input && !feed.data.is_empty() {
                let mut escaped = Vec::with_capacity(feed.data.len() + 4);
                for &byte in &feed.data {
                    escaped.push(byte);
                    if byte == IAC {
                        escaped.push(IAC);
                    }
                }
                if write_bytes(&mut socket, &escaped).await.is_err() {
                    break;
                }
            }
            if behavior.protocol_error_after_input && !feed.data.is_empty() && !protocol_error_sent
            {
                protocol_error_sent = true;
                if write_bytes(&mut socket, &[IAC, SE]).await.is_err() {
                    break;
                }
            }
            if behavior.close_after_input
                && state
                    .lock()
                    .expect("state")
                    .input
                    .windows(b"exit".len())
                    .any(|window| window == b"exit")
            {
                let _ = write_bytes(&mut socket, b"bye\r\n").await;
                break;
            }
        }
        state.lock().expect("state").client_closed = true;
        Ok(())
    }

    async fn wait_for_state(
        server: &MockTelnetServer,
        timeout: Duration,
        predicate: impl Fn(&MockTelnetState) -> bool,
    ) {
        let started = Instant::now();
        loop {
            if predicate(&server.state.lock().expect("state")) {
                return;
            }
            assert!(
                started.elapsed() < timeout,
                "mock telnet condition timed out"
            );
            sleep(Duration::from_millis(5)).await;
        }
    }

    async fn collect_until(
        session: &TelnetSession,
        timeout: Duration,
        mut done: impl FnMut(&[TelnetSessionEvent], &[u8]) -> bool,
    ) -> (Vec<TelnetSessionEvent>, Vec<u8>) {
        let started = Instant::now();
        let mut events = Vec::new();
        let mut output = Vec::new();
        loop {
            for event in session.drain() {
                if let TelnetSessionEvent::Data(data) = &event {
                    output.extend_from_slice(data);
                }
                let closed = matches!(event, TelnetSessionEvent::Closed);
                events.push(event);
                if done(&events, &output) || closed {
                    return (events, output);
                }
            }
            assert!(started.elapsed() < timeout, "telnet session event timeout");
            sleep(Duration::from_millis(5)).await;
        }
    }

    async fn collect_until_output(
        session: &TelnetSession,
        expected: &[u8],
    ) -> (Vec<TelnetSessionEvent>, Vec<u8>) {
        collect_until(session, Duration::from_secs(3), |_, output| {
            output
                .windows(expected.len())
                .any(|window| window == expected)
        })
        .await
    }

    async fn collect_until_closed(session: &TelnetSession) -> (Vec<TelnetSessionEvent>, Vec<u8>) {
        collect_until(session, Duration::from_secs(3), |events, _| {
            events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Closed))
        })
        .await
    }

    fn config(server: &MockTelnetServer) -> TelnetRuntimeConfig {
        TelnetRuntimeConfig::new("127.0.0.1", server.address.port())
            .with_timeouts(Duration::from_secs(2), Duration::from_secs(2))
            .with_max_buffer_bytes(1024)
    }

    #[test]
    fn telnet_config_validates_bounds_and_errors_have_stable_codes() {
        let config = TelnetRuntimeConfig::new("127.0.0.1", 2323)
            .with_terminal_type("vt100")
            .with_size(132, 43)
            .with_timeouts(Duration::from_millis(250), Duration::from_millis(500))
            .with_max_buffer_bytes(2048);
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 2323);
        assert_eq!(config.terminal_type, "vt100");
        assert_eq!((config.cols, config.rows), (132, 43));
        assert_eq!(config.connect_timeout, Duration::from_millis(250));
        assert_eq!(config.idle_timeout, Duration::from_millis(500));
        assert_eq!(config.max_buffer_bytes, 2048);
        config.validate().expect("valid config");
        assert!(format!("{config:?}").contains("127.0.0.1"));

        let invalid_configs = [
            TelnetRuntimeConfig::new("", 23),
            TelnetRuntimeConfig::new(" localhost ", 23),
            TelnetRuntimeConfig::new("localhost", 0),
            TelnetRuntimeConfig::new("localhost", 23).with_terminal_type(""),
            TelnetRuntimeConfig::new("localhost", 23).with_terminal_type("xterm 256color"),
            TelnetRuntimeConfig::new("localhost", 23).with_terminal_type("a".repeat(65)),
            TelnetRuntimeConfig::new("localhost", 23).with_size(0, 24),
            TelnetRuntimeConfig::new("localhost", 23).with_size(80, 0),
            TelnetRuntimeConfig::new("localhost", 23).with_size(MAX_TELNET_DIMENSION + 1, 24),
            TelnetRuntimeConfig::new("localhost", 23)
                .with_timeouts(Duration::ZERO, Duration::from_millis(1)),
            TelnetRuntimeConfig::new("localhost", 23)
                .with_timeouts(Duration::from_secs(3_601), Duration::from_millis(1)),
            TelnetRuntimeConfig::new("localhost", 23)
                .with_timeouts(Duration::from_millis(1), Duration::ZERO),
            TelnetRuntimeConfig::new("localhost", 23).with_max_buffer_bytes(0),
            TelnetRuntimeConfig::new("localhost", 23)
                .with_max_buffer_bytes(MAX_TELNET_BUFFER_BYTES + 1),
        ];
        for invalid in invalid_configs {
            let error = invalid.validate().expect_err("invalid config");
            assert_eq!(error.code(), "TELNET_INVALID_CONFIG");
            assert!(error.to_string().contains("Telnet"));
        }
        let error = start_telnet_session(TelnetRuntimeConfig::new("localhost", 23), 0, 24)
            .expect_err("invalid size must fail before spawning");
        assert_eq!(error.code(), "TELNET_INVALID_CONFIG");
    }

    #[test]
    fn native_runtime_telnet_probe_session_and_non_ssh_gates() {
        let server_runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("server runtime");
        let server = server_runtime.block_on(MockTelnetServer::start(MockTelnetBehavior {
            send_banner: true,
            echo_input: true,
            close_after_input: false,
            ..MockTelnetBehavior::default()
        }));
        let temp = tempfile::tempdir().expect("tempdir");
        let paths = RuntimePaths::for_data_dir(temp.path().join("workspace"));
        let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Telnet console".to_owned()),
                protocol: Some("telnet".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("demo".to_owned()),
                ..MachineInput::default()
            })
            .expect("create telnet node");
        let node_id = node.id.to_string();
        assert_eq!(node.protocol, MachineProtocol::Telnet);

        let checked = runtime.check_node_blocking(&node_id).expect("probe telnet");
        assert_eq!(checked.status, MachineStatus::Online);
        assert!(checked.refresh_error.is_empty());
        assert!(!paths.data_dir.join("known-hosts").exists());

        let error = runtime
            .open_terminal_blocking(&node_id, 80, 24)
            .expect_err("ssh terminal entrypoint must gate telnet");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert!(error.to_string().contains("Telnet"));
        for result in [
            runtime.probe_host_key_blocking(&node_id).map(|_| ()),
            runtime.reset_host_key_blocking(&node_id).map(|_| ()),
        ] {
            let error = result.expect_err("telnet host key gate");
            assert_eq!(error.code(), "INVALID_ARGUMENT");
            assert!(error.to_string().contains("仅支持 SSH 节点"));
        }
        assert!(!paths.data_dir.join("known-hosts").exists());

        let session = runtime
            .open_telnet_terminal_blocking(&node_id, 80, 24)
            .expect("open telnet session");
        let (events, output) = server_runtime.block_on(collect_until_output(&session, b"welcome"));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Connected)),
            "{events:?}"
        );
        assert!(output.windows(7).any(|window| window == b"welcome"));
        assert!(session.resize(100, 30));
        assert!(session.send_input(b"demo\r\n".to_vec()));
        server_runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        if server
                            .state
                            .lock()
                            .expect("mock state")
                            .input
                            .windows(6)
                            .any(|window| window == b"demo\r\n")
                        {
                            break;
                        }
                        sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
            })
            .expect("telnet input delivered");
        session.close();
        let closed = server_runtime.block_on(collect_until_closed(&session));
        assert!(
            closed
                .0
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Closed)),
            "{:?}",
            closed.0
        );

        let proxied = runtime
            .create_node_blocking(MachineInput {
                name: Some("Telnet proxy".to_owned()),
                protocol: Some("telnet".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(u32::from(server.address.port())),
                user: Some("demo".to_owned()),
                proxy_jump: Some("ops@jump.example:22".to_owned()),
                ..MachineInput::default()
            })
            .expect("create proxied telnet");
        let error = runtime
            .open_telnet_terminal_blocking(&proxied.id.to_string(), 80, 24)
            .expect_err("telnet proxy gate");
        assert_eq!(error.code(), "INVALID_ARGUMENT");
        assert!(error.to_string().contains("ProxyJump"));
        let checked = runtime
            .check_node_blocking(&proxied.id.to_string())
            .expect("probe proxied telnet");
        assert_eq!(checked.status, MachineStatus::Offline);
        assert!(
            checked.refresh_error.contains("ProxyJump"),
            "{:?}",
            checked.refresh_error
        );

        let mut failed_input = MachineInput {
            name: Some("Offline Telnet".to_owned()),
            protocol: Some("telnet".to_owned()),
            host: Some("127.0.0.1".to_owned()),
            user: Some("demo".to_owned()),
            auth_value: Some(SecretString::from("must-not-leak")),
            ..MachineInput::default()
        };
        let listener = server_runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("listener");
        let unavailable = listener.local_addr().expect("address").port();
        drop(listener);
        failed_input.port = Some(u32::from(unavailable));
        let offline = runtime
            .create_node_blocking(failed_input)
            .expect("offline telnet");
        let checked = runtime
            .check_node_blocking(&offline.id.to_string())
            .expect("probe offline telnet");
        assert_eq!(checked.status, MachineStatus::Offline);
        assert!(
            checked.refresh_error.contains("TELNET_IO_ERROR"),
            "{:?}",
            checked.refresh_error
        );
        assert!(!checked.refresh_error.contains("must-not-leak"));
    }

    #[tokio::test]
    async fn telnet_session_negotiates_options_and_assembles_fragmented_output() {
        let server = MockTelnetServer::start(MockTelnetBehavior {
            fragment_handshake: true,
            send_banner: true,
            ..MockTelnetBehavior::default()
        })
        .await;
        let session =
            start_telnet_session(config(&server).with_terminal_type("xterm-256color"), 80, 24)
                .expect("start session");
        let (events, output) = collect_until_output(&session, b"welcome-\xFFworld\r\n").await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Connected))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Error(_)))
        );
        assert_eq!(output, b"welcome-\xFFworld\r\n");
        wait_for_state(&server, Duration::from_secs(3), |state| {
            state.negotiation.contains(&(DO, TELNET_OPT_ECHO))
                && state.negotiation.contains(&(DO, TELNET_OPT_SGA))
                && state.negotiation.contains(&(WILL, TELNET_OPT_TTYPE))
                && state.negotiation.contains(&(WILL, TELNET_OPT_NAWS))
                && state.naws.contains(&(80, 24))
                && state.terminal_type.as_deref() == Some("xterm-256color")
        })
        .await;
        assert!(!session.is_closed());
        session.close();
    }

    #[tokio::test]
    async fn telnet_send_input_echoes_and_escapes_iac_bytes() {
        let server = MockTelnetServer::start(MockTelnetBehavior {
            echo_input: true,
            ..MockTelnetBehavior::default()
        })
        .await;
        let session = start_telnet_session(config(&server), 80, 24).expect("start session");
        collect_until_output(&session, b"welcome-literal\r\n").await;
        assert!(session.send_input(b"whoami\r".to_vec()));
        let (events, output) = collect_until_output(&session, b"whoami\r").await;
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Error(_)))
        );
        assert!(
            output
                .windows(b"whoami\r".len())
                .any(|window| window == b"whoami\r")
        );
        assert!(session.send_bytes(&[b'a', IAC, b'b']));
        collect_until_output(&session, &[b'a', IAC, b'b']).await;
        wait_for_state(&server, Duration::from_secs(3), |state| {
            state
                .input
                .windows(3)
                .any(|window| window == [b'a', IAC, b'b'])
        })
        .await;
        session.close();
    }

    #[tokio::test]
    async fn telnet_sensitive_input_is_zeroized_from_view_and_never_appears_in_errors() {
        let server = MockTelnetServer::start(MockTelnetBehavior {
            protocol_error_after_input: true,
            ..MockTelnetBehavior::default()
        })
        .await;
        let session = start_telnet_session(config(&server), 80, 24).expect("start session");
        collect_until_output(&session, b"welcome-literal\r\n").await;
        let secret = b"secret-password\r";
        assert!(session.send_input(secret.to_vec()));
        wait_for_state(&server, Duration::from_secs(3), |state| {
            state
                .input
                .windows(secret.len())
                .any(|window| window == secret)
        })
        .await;
        let (events, _) = collect_until_closed(&session).await;
        let error = events
            .iter()
            .find_map(|event| match event {
                TelnetSessionEvent::Error(message) => Some(message.clone()),
                _ => None,
            })
            .expect("protocol error event");
        assert!(error.starts_with("TELNET_PROTOCOL_ERROR:"), "{error}");
        assert!(error.contains("Telnet 协议错误"));
        assert!(!error.contains("secret-password"));
        assert!(!format!("{session:?}").contains("secret-password"));
        assert!(session.is_closed());
        assert!(!session.send_input(b"secret-password".to_vec()));
    }

    #[tokio::test]
    async fn telnet_resize_emits_naws_and_rejects_invalid_dimensions() {
        let server = MockTelnetServer::start(MockTelnetBehavior::default()).await;
        let session = start_telnet_session(config(&server).with_size(100, 30), 100, 30)
            .expect("start session");
        wait_for_state(&server, Duration::from_secs(3), |state| {
            state.naws.contains(&(100, 30))
        })
        .await;
        assert!(session.resize(132, 43));
        wait_for_state(&server, Duration::from_secs(3), |state| {
            state.naws.contains(&(132, 43))
        })
        .await;
        assert!(!session.resize(0, 24));
        assert!(!session.resize(80, 0));
        assert!(!session.resize(MAX_TELNET_DIMENSION + 1, 24));
        wait_for_state(&server, Duration::from_secs(3), |state| {
            state.naws == vec![(100, 30), (132, 43)]
        })
        .await;
        session.close();
    }

    #[tokio::test]
    async fn telnet_close_cancels_session_without_error_and_closes_socket() {
        let server = MockTelnetServer::start(MockTelnetBehavior::default()).await;
        let session = start_telnet_session(config(&server), 80, 24).expect("start session");
        collect_until_output(&session, b"welcome-literal\r\n").await;
        session.close();
        assert!(session.is_closed());
        assert!(!session.send_input(b"after-close".to_vec()));
        let (events, _) = collect_until_closed(&session).await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Closed))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Error(_)))
        );
        wait_for_state(&server, Duration::from_secs(3), |state| state.client_closed).await;
    }

    #[tokio::test]
    async fn telnet_drop_cancels_driver_and_releases_connection() {
        let server = MockTelnetServer::start(MockTelnetBehavior {
            silent_after_connect: true,
            ..MockTelnetBehavior::default()
        })
        .await;
        let session = start_telnet_session(config(&server), 80, 24).expect("start session");
        wait_for_state(&server, Duration::from_secs(3), |state| state.connected).await;
        drop(session);
        wait_for_state(&server, Duration::from_secs(3), |state| state.client_closed).await;
    }

    #[tokio::test]
    async fn telnet_idle_timeout_reports_stable_error_and_cleans_up() {
        let server = MockTelnetServer::start(MockTelnetBehavior {
            silent_after_connect: true,
            ..MockTelnetBehavior::default()
        })
        .await;
        let session = start_telnet_session(
            config(&server).with_timeouts(Duration::from_secs(1), Duration::from_millis(60)),
            80,
            24,
        )
        .expect("start session");
        let (events, _) = collect_until_closed(&session).await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Connected))
        );
        let error = events
            .iter()
            .find_map(|event| match event {
                TelnetSessionEvent::Error(message) => Some(message.clone()),
                _ => None,
            })
            .expect("idle timeout error");
        assert!(error.starts_with("TELNET_TIMEOUT:"), "{error}");
        assert!(error.contains("Telnet 操作超时"));
        assert!(session.is_closed());
        wait_for_state(&server, Duration::from_secs(3), |state| state.client_closed).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn telnet_connection_failure_cleans_up_for_async_and_blocking_start() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let address = listener.local_addr().expect("address");
        drop(listener);
        let config = TelnetRuntimeConfig::new("127.0.0.1", address.port())
            .with_timeouts(Duration::from_millis(500), Duration::from_millis(500));
        let session = start_telnet_session(config.clone(), 80, 24).expect("start session");
        let (events, _) = collect_until_closed(&session).await;
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Connected))
        );
        let error = events
            .iter()
            .find_map(|event| match event {
                TelnetSessionEvent::Error(message) => Some(message.clone()),
                _ => None,
            })
            .expect("connection error event");
        assert!(error.starts_with("TELNET_IO_ERROR:"), "{error}");
        assert!(error.contains("Telnet 网络 I/O 错误"));
        assert!(session.is_closed());

        let blocking =
            tokio::task::spawn_blocking(move || start_telnet_session_blocking(config, 80, 24))
                .await
                .expect("join blocking");
        let error = blocking.expect_err("refused connection must fail");
        assert_eq!(error.code(), "TELNET_IO_ERROR");
        assert!(error.to_string().contains("Telnet I/O 错误"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn telnet_blocking_start_returns_ready_session() {
        let server = MockTelnetServer::start(MockTelnetBehavior::default()).await;
        let config = config(&server);
        let session =
            tokio::task::spawn_blocking(move || start_telnet_session_blocking(config, 80, 24))
                .await
                .expect("join blocking")
                .expect("blocking start");
        let (events, output) = collect_until_output(&session, b"welcome-literal\r\n").await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Connected))
        );
        assert_eq!(output, b"welcome-literal\r\n");
        session.close();
        wait_for_state(&server, Duration::from_secs(3), |state| state.client_closed).await;
    }

    #[tokio::test]
    async fn telnet_output_queue_coalesces_data_and_applies_bounded_backpressure() {
        let queue = Arc::new(TelnetEventQueue::new(8));
        let cancel = CancellationToken::new();
        assert!(queue.push_data(vec![b'a'; 3], &cancel).await);
        assert!(queue.push_data(vec![b'b'; 3], &cancel).await);
        assert_eq!(
            queue.try_recv(),
            Some(TelnetSessionEvent::Data(vec![
                b'a', b'a', b'a', b'b', b'b', b'b'
            ]))
        );

        assert!(queue.push_data(vec![b'x'; 8], &cancel).await);
        let blocked_queue = Arc::clone(&queue);
        let blocked_cancel = cancel.clone();
        let blocked = tokio::spawn(async move {
            blocked_queue
                .push_data(vec![b'y'; 4], &blocked_cancel)
                .await
        });
        sleep(Duration::from_millis(30)).await;
        assert!(!blocked.is_finished());
        assert_eq!(
            queue.try_recv(),
            Some(TelnetSessionEvent::Data(vec![b'x'; 8]))
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(1), blocked)
                .await
                .expect("blocked producer timeout")
                .expect("join blocked producer")
        );
        assert_eq!(
            queue.try_recv(),
            Some(TelnetSessionEvent::Data(vec![b'y'; 4]))
        );

        assert!(queue.push_data(vec![b'z'; 8], &cancel).await);
        let cancelled_queue = Arc::clone(&queue);
        let cancelled_cancel = cancel.clone();
        let cancelled = tokio::spawn(async move {
            cancelled_queue
                .push_data(vec![b'w'; 8], &cancelled_cancel)
                .await
        });
        sleep(Duration::from_millis(20)).await;
        assert!(!cancelled.is_finished());
        cancel.cancel();
        assert!(!cancelled.await.expect("join cancelled producer"));
    }

    #[tokio::test]
    async fn telnet_remote_close_emits_exit_and_closed() {
        let server = MockTelnetServer::start(MockTelnetBehavior {
            close_after_input: true,
            ..MockTelnetBehavior::default()
        })
        .await;
        let session = start_telnet_session(config(&server), 80, 24).expect("start session");
        collect_until_output(&session, b"welcome-literal\r\n").await;
        assert!(session.send_input(b"exit\r".to_vec()));
        let (events, output) = collect_until_closed(&session).await;
        assert!(
            output
                .windows(b"bye\r\n".len())
                .any(|window| window == b"bye\r\n")
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Exited(None)))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Closed))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TelnetSessionEvent::Error(_)))
        );
        assert!(session.is_closed());
    }
}

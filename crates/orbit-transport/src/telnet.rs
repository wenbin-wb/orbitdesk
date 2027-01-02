//! Pure Rust Telnet client with RFC 854 / 855 IAC negotiation support.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroize as _;

use crate::error::TransportError;
use crate::target::TcpTarget;

pub const TELNET_OPT_ECHO: u8 = 1;
pub const TELNET_OPT_SGA: u8 = 3;
pub const TELNET_OPT_TTYPE: u8 = 24;
pub const TELNET_OPT_NAWS: u8 = 31;

pub const MAX_TELNET_DIMENSION: u16 = 1_000;
pub const MAX_TELNET_TERMINAL_TYPE_BYTES: usize = 64;
pub const MAX_TELNET_SUBNEGOTIATION_BYTES: usize = 4_096;
pub const MAX_TELNET_NEGOTIATION_MESSAGES: usize = 256;
pub const DEFAULT_TELNET_MAX_BUFFER_BYTES: usize = 64 * 1024;
pub const MAX_TELNET_BUFFER_BYTES: usize = 1_048_576;
const READ_CHUNK_BYTES: usize = 8 * 1024;
const MIN_TELNET_TIMEOUT: Duration = Duration::from_millis(1);
const MAX_TELNET_TIMEOUT: Duration = Duration::from_secs(3_600);
const MAX_TELNET_SUBNEGOTIATION_REPLIES: usize = 256;

const IAC: u8 = 255;
const SE: u8 = 240;
const NOP: u8 = 241;
const DM: u8 = 242;
const BRK: u8 = 243;
const IP: u8 = 244;
const AO: u8 = 245;
const AYT: u8 = 246;
const EC: u8 = 247;
const EL: u8 = 248;
const GA: u8 = 249;
const SB: u8 = 250;
const WILL: u8 = 251;
const WONT: u8 = 252;
const DO: u8 = 253;
const DONT: u8 = 254;

const TTYPE_IS: u8 = 0;
const TTYPE_SEND: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelnetEvent {
    Data(Vec<u8>),
    WindowSize { cols: u16, rows: u16 },
    PeerEcho(bool),
    Subnegotiation { option: u8, payload: Vec<u8> },
    Closed,
}

#[derive(Clone)]
pub struct TelnetConfig {
    pub host: String,
    pub port: u16,
    pub terminal_type: String,
    pub cols: u16,
    pub rows: u16,
    pub connect_timeout: Duration,
    pub io_timeout: Duration,
    pub max_buffer_bytes: usize,
    pub cancel: CancellationToken,
}

impl Default for TelnetConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 23,
            terminal_type: "xterm-256color".to_owned(),
            cols: 80,
            rows: 24,
            connect_timeout: Duration::from_secs(10),
            io_timeout: Duration::from_secs(30),
            max_buffer_bytes: DEFAULT_TELNET_MAX_BUFFER_BYTES,
            cancel: CancellationToken::new(),
        }
    }
}

impl fmt::Debug for TelnetConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TelnetConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("terminal_type", &self.terminal_type)
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .field("connect_timeout", &self.connect_timeout)
            .field("io_timeout", &self.io_timeout)
            .field("max_buffer_bytes", &self.max_buffer_bytes)
            .finish()
    }
}

impl TelnetConfig {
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

    pub fn with_timeouts(mut self, connect_timeout: Duration, io_timeout: Duration) -> Self {
        self.connect_timeout = connect_timeout;
        self.io_timeout = io_timeout;
        self
    }

    pub fn with_max_buffer_bytes(mut self, max_buffer_bytes: usize) -> Self {
        self.max_buffer_bytes = max_buffer_bytes;
        self
    }

    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }

    pub fn validate(&self) -> Result<(), TransportError> {
        TcpTarget::new(&self.host, self.port)
            .map_err(|_| TransportError::TelnetInvalidConfig("Telnet 主机或端口无效".to_owned()))?;
        validate_terminal_type(&self.terminal_type)?;
        validate_dimensions(self.cols, self.rows)?;
        validate_timeout(self.connect_timeout, "Telnet 连接超时")?;
        validate_timeout(self.io_timeout, "Telnet I/O 超时")?;
        validate_buffer_size(self.max_buffer_bytes)?;
        Ok(())
    }
}

impl From<&TelnetConfig> for TelnetConfig {
    fn from(config: &TelnetConfig) -> Self {
        config.clone()
    }
}

fn validate_terminal_type(terminal_type: &str) -> Result<(), TransportError> {
    if terminal_type.is_empty()
        || terminal_type.len() > MAX_TELNET_TERMINAL_TYPE_BYTES
        || !terminal_type
            .bytes()
            .all(|byte| (0x21..=0x7e).contains(&byte))
    {
        return Err(TransportError::TelnetInvalidConfig(
            "Telnet terminal_type 无效".to_owned(),
        ));
    }
    Ok(())
}

fn validate_dimensions(cols: u16, rows: u16) -> Result<(), TransportError> {
    if cols == 0 || rows == 0 || cols > MAX_TELNET_DIMENSION || rows > MAX_TELNET_DIMENSION {
        return Err(TransportError::TelnetInvalidConfig(format!(
            "Telnet 终端尺寸必须在 1 到 {MAX_TELNET_DIMENSION} 之间"
        )));
    }
    Ok(())
}

fn validate_timeout(value: Duration, label: &'static str) -> Result<(), TransportError> {
    if value < MIN_TELNET_TIMEOUT || value > MAX_TELNET_TIMEOUT {
        return Err(TransportError::TelnetInvalidConfig(format!(
            "{label}必须在 1ms 到 3600s 之间"
        )));
    }
    Ok(())
}

fn validate_buffer_size(size: usize) -> Result<(), TransportError> {
    if size == 0 || size > MAX_TELNET_BUFFER_BYTES {
        return Err(TransportError::TelnetInvalidConfig(format!(
            "Telnet 缓冲区大小必须在 1 到 {MAX_TELNET_BUFFER_BYTES} 字节之间"
        )));
    }
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct OptionNegotiation {
    local_enabled: bool,
    remote_enabled: bool,
    last_local: Option<u8>,
    last_remote: Option<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Data,
    Iac,
    Will,
    Wont,
    Do,
    Dont,
    SbOption,
    SbData,
    SbIac,
}

pub struct TelnetParser {
    state: ParserState,
    terminal_type: Vec<u8>,
    cols: u16,
    rows: u16,
    max_buffer_bytes: usize,
    sb_option: u8,
    sb_payload: Vec<u8>,
    outbound: Vec<u8>,
    options: [OptionNegotiation; 256],
    negotiation_count: usize,
    subnegotiation_reply_count: usize,
    peer_echo: bool,
    naws_active: bool,
}

impl fmt::Debug for TelnetParser {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TelnetParser")
            .field(
                "terminal_type",
                &String::from_utf8_lossy(&self.terminal_type),
            )
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .field("max_buffer_bytes", &self.max_buffer_bytes)
            .field("peer_echo", &self.peer_echo)
            .field("naws_active", &self.naws_active)
            .finish_non_exhaustive()
    }
}

impl TelnetParser {
    pub fn new(
        terminal_type: impl Into<String>,
        cols: u16,
        rows: u16,
        max_buffer_bytes: usize,
    ) -> Result<Self, TransportError> {
        let terminal_type = terminal_type.into();
        validate_terminal_type(&terminal_type)?;
        validate_dimensions(cols, rows)?;
        validate_buffer_size(max_buffer_bytes)?;
        Ok(Self {
            state: ParserState::Data,
            terminal_type: terminal_type.into_bytes(),
            cols,
            rows,
            max_buffer_bytes,
            sb_option: 0,
            sb_payload: Vec::with_capacity(64),
            outbound: Vec::new(),
            options: [OptionNegotiation::default(); 256],
            negotiation_count: 0,
            subnegotiation_reply_count: 0,
            peer_echo: false,
            naws_active: false,
        })
    }

    pub fn peer_echo(&self) -> bool {
        self.peer_echo
    }

    pub fn window_size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    pub fn take_outbound(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.outbound)
    }

    pub fn reset(&mut self) {
        self.state = ParserState::Data;
        self.sb_option = 0;
        self.sb_payload.clear();
        self.outbound.clear();
        self.options = [OptionNegotiation::default(); 256];
        self.negotiation_count = 0;
        self.subnegotiation_reply_count = 0;
        self.peer_echo = false;
        self.naws_active = false;
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<Vec<TelnetEvent>, TransportError> {
        validate_dimensions(cols, rows)?;
        self.cols = cols;
        self.rows = rows;
        let mut events = Vec::new();
        if self.naws_active {
            self.queue_naws();
            events.push(TelnetEvent::WindowSize { cols, rows });
        }
        Ok(events)
    }

    pub fn feed(&mut self, input: &[u8]) -> Result<Vec<TelnetEvent>, TransportError> {
        let mut events = Vec::new();
        let mut data = Vec::new();
        for &byte in input {
            match self.state {
                ParserState::Data => {
                    if byte == IAC {
                        flush_data(&mut data, &mut events, self.max_buffer_bytes);
                        self.state = ParserState::Iac;
                    } else {
                        data.push(byte);
                        if data.len() >= self.max_buffer_bytes {
                            flush_data(&mut data, &mut events, self.max_buffer_bytes);
                        }
                    }
                }
                ParserState::Iac => match byte {
                    IAC => {
                        data.push(IAC);
                        self.state = ParserState::Data;
                    }
                    WILL => self.state = ParserState::Will,
                    WONT => self.state = ParserState::Wont,
                    DO => self.state = ParserState::Do,
                    DONT => self.state = ParserState::Dont,
                    SB => self.state = ParserState::SbOption,
                    NOP | DM | BRK | IP | AO | AYT | EC | EL | GA => {
                        self.state = ParserState::Data;
                    }
                    SE => {
                        return Err(TransportError::TelnetProtocol(
                            "意外的子协商结束符".to_owned(),
                        ));
                    }
                    _ => {
                        return Err(TransportError::TelnetProtocol("非法 IAC 命令".to_owned()));
                    }
                },
                ParserState::Will | ParserState::Wont | ParserState::Do | ParserState::Dont => {
                    if byte == IAC {
                        return Err(TransportError::TelnetProtocol(
                            "IAC 选项字节无效".to_owned(),
                        ));
                    }
                    let command = self.state;
                    self.state = ParserState::Data;
                    match command {
                        ParserState::Will => self.on_will(byte, &mut events)?,
                        ParserState::Wont => self.on_wont(byte, &mut events)?,
                        ParserState::Do => self.on_do(byte, &mut events)?,
                        ParserState::Dont => self.on_dont(byte)?,
                        _ => {}
                    }
                }
                ParserState::SbOption => {
                    if byte == IAC {
                        return Err(TransportError::TelnetProtocol(
                            "子协商选项字节无效".to_owned(),
                        ));
                    }
                    self.sb_option = byte;
                    self.sb_payload.clear();
                    self.state = ParserState::SbData;
                }
                ParserState::SbData => {
                    if byte == IAC {
                        self.state = ParserState::SbIac;
                    } else {
                        if self.sb_payload.len() >= MAX_TELNET_SUBNEGOTIATION_BYTES {
                            return Err(TransportError::TelnetProtocol(
                                "Telnet 子协商负载超过上限".to_owned(),
                            ));
                        }
                        self.sb_payload.push(byte);
                    }
                }
                ParserState::SbIac => match byte {
                    SE => {
                        self.state = ParserState::Data;
                        self.finish_subnegotiation(&mut events)?;
                    }
                    IAC => {
                        if self.sb_payload.len() >= MAX_TELNET_SUBNEGOTIATION_BYTES {
                            return Err(TransportError::TelnetProtocol(
                                "Telnet 子协商负载超过上限".to_owned(),
                            ));
                        }
                        self.sb_payload.push(IAC);
                        self.state = ParserState::SbData;
                    }
                    _ => {
                        return Err(TransportError::TelnetProtocol("非法子协商转义".to_owned()));
                    }
                },
            }
        }
        flush_data(&mut data, &mut events, self.max_buffer_bytes);
        Ok(events)
    }

    fn finish_subnegotiation(
        &mut self,
        events: &mut Vec<TelnetEvent>,
    ) -> Result<(), TransportError> {
        let option = self.sb_option;
        let payload = std::mem::take(&mut self.sb_payload);
        match option {
            TELNET_OPT_TTYPE => {
                if payload.as_slice() == [TTYPE_SEND]
                    && self.options[usize::from(TELNET_OPT_TTYPE)].local_enabled
                {
                    self.reserve_subnegotiation_reply()?;
                    let mut response = Vec::with_capacity(1 + self.terminal_type.len());
                    response.push(TTYPE_IS);
                    response.extend_from_slice(&self.terminal_type);
                    self.queue_subnegotiation(TELNET_OPT_TTYPE, &response);
                }
                events.push(TelnetEvent::Subnegotiation { option, payload });
            }
            TELNET_OPT_NAWS => {
                if payload.len() != 4 {
                    return Err(TransportError::TelnetProtocol(
                        "Telnet NAWS 子协商长度无效".to_owned(),
                    ));
                }
                let cols = u16::from_be_bytes([payload[0], payload[1]]);
                let rows = u16::from_be_bytes([payload[2], payload[3]]);
                if cols == 0
                    || rows == 0
                    || cols > MAX_TELNET_DIMENSION
                    || rows > MAX_TELNET_DIMENSION
                {
                    return Err(TransportError::TelnetProtocol(format!(
                        "Telnet NAWS 尺寸必须在 1 到 {MAX_TELNET_DIMENSION} 之间"
                    )));
                }
                events.push(TelnetEvent::Subnegotiation { option, payload });
            }
            _ => {
                events.push(TelnetEvent::Subnegotiation { option, payload });
            }
        }
        Ok(())
    }

    fn on_do(&mut self, option: u8, events: &mut Vec<TelnetEvent>) -> Result<(), TransportError> {
        let supported = matches!(option, TELNET_OPT_SGA | TELNET_OPT_TTYPE | TELNET_OPT_NAWS);
        let state = self.options[usize::from(option)];
        if supported {
            if !state.local_enabled {
                self.queue_negotiation(WILL, option, true)?;
                self.options[usize::from(option)].local_enabled = true;
                if option == TELNET_OPT_NAWS && !self.naws_active {
                    self.naws_active = true;
                    self.queue_naws();
                    events.push(TelnetEvent::WindowSize {
                        cols: self.cols,
                        rows: self.rows,
                    });
                }
            }
        } else if state.local_enabled || state.last_local != Some(WONT) {
            self.queue_negotiation(WONT, option, true)?;
            self.options[usize::from(option)].local_enabled = false;
        }
        Ok(())
    }

    fn on_dont(&mut self, option: u8) -> Result<(), TransportError> {
        let state = self.options[usize::from(option)];
        if state.local_enabled {
            self.queue_negotiation(WONT, option, true)?;
            let state = &mut self.options[usize::from(option)];
            state.local_enabled = false;
            if option == TELNET_OPT_NAWS {
                self.naws_active = false;
            }
        } else if state.last_local == Some(WONT) {
            self.options[usize::from(option)].last_local = None;
        }
        Ok(())
    }

    fn on_will(&mut self, option: u8, events: &mut Vec<TelnetEvent>) -> Result<(), TransportError> {
        let supported = matches!(option, TELNET_OPT_ECHO | TELNET_OPT_SGA);
        let state = self.options[usize::from(option)];
        if supported {
            if !state.remote_enabled {
                self.queue_negotiation(DO, option, false)?;
                self.options[usize::from(option)].remote_enabled = true;
                if option == TELNET_OPT_ECHO && !self.peer_echo {
                    self.peer_echo = true;
                    events.push(TelnetEvent::PeerEcho(true));
                }
            }
        } else if state.remote_enabled || state.last_remote != Some(DONT) {
            self.queue_negotiation(DONT, option, false)?;
            self.options[usize::from(option)].remote_enabled = false;
        }
        Ok(())
    }

    fn on_wont(&mut self, option: u8, events: &mut Vec<TelnetEvent>) -> Result<(), TransportError> {
        let state = self.options[usize::from(option)];
        if state.remote_enabled {
            self.queue_negotiation(DONT, option, false)?;
            self.options[usize::from(option)].remote_enabled = false;
        } else if state.last_remote == Some(DONT) {
            self.options[usize::from(option)].last_remote = None;
        }
        if option == TELNET_OPT_ECHO && self.peer_echo {
            self.peer_echo = false;
            events.push(TelnetEvent::PeerEcho(false));
        }
        Ok(())
    }

    fn queue_negotiation(
        &mut self,
        command: u8,
        option: u8,
        local: bool,
    ) -> Result<(), TransportError> {
        let state = &mut self.options[usize::from(option)];
        let last = if local {
            &mut state.last_local
        } else {
            &mut state.last_remote
        };
        if *last == Some(command) {
            return Ok(());
        }
        self.reserve_negotiation_reply()?;
        let state = &mut self.options[usize::from(option)];
        let last = if local {
            &mut state.last_local
        } else {
            &mut state.last_remote
        };
        *last = Some(command);
        self.outbound.extend_from_slice(&[IAC, command, option]);
        Ok(())
    }

    fn reserve_negotiation_reply(&mut self) -> Result<(), TransportError> {
        if self.negotiation_count >= MAX_TELNET_NEGOTIATION_MESSAGES {
            return Err(TransportError::TelnetProtocol(
                "Telnet 协商回复数量超过上限".to_owned(),
            ));
        }
        self.negotiation_count = self.negotiation_count.saturating_add(1);
        Ok(())
    }

    fn reserve_subnegotiation_reply(&mut self) -> Result<(), TransportError> {
        if self.subnegotiation_reply_count >= MAX_TELNET_SUBNEGOTIATION_REPLIES {
            return Err(TransportError::TelnetProtocol(
                "Telnet 子协商回复数量超过上限".to_owned(),
            ));
        }
        self.subnegotiation_reply_count = self.subnegotiation_reply_count.saturating_add(1);
        Ok(())
    }

    fn queue_subnegotiation(&mut self, option: u8, payload: &[u8]) {
        self.outbound.extend_from_slice(&[IAC, SB, option]);
        for &byte in payload {
            self.outbound.push(byte);
            if byte == IAC {
                self.outbound.push(IAC);
            }
        }
        self.outbound.extend_from_slice(&[IAC, SE]);
    }

    fn queue_naws(&mut self) {
        let cols = self.cols.to_be_bytes();
        let rows = self.rows.to_be_bytes();
        self.queue_subnegotiation(TELNET_OPT_NAWS, &[cols[0], cols[1], rows[0], rows[1]]);
    }
}

fn flush_data(data: &mut Vec<u8>, events: &mut Vec<TelnetEvent>, max_bytes: usize) {
    if data.is_empty() {
        return;
    }
    let bytes = std::mem::take(data);
    for chunk in bytes.chunks(max_bytes) {
        events.push(TelnetEvent::Data(chunk.to_vec()));
    }
}

enum IoOutcome<T> {
    Ok(T),
    Cancelled,
    Timeout,
    Io(std::io::Error),
}

async fn read_stream(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    timeout_duration: Duration,
    cancel: &CancellationToken,
) -> IoOutcome<usize> {
    tokio::select! {
        _ = cancel.cancelled() => IoOutcome::Cancelled,
        result = timeout(timeout_duration, stream.read(buffer)) => match result {
            Ok(Ok(read)) => IoOutcome::Ok(read),
            Ok(Err(error)) => IoOutcome::Io(error),
            Err(_) => IoOutcome::Timeout,
        }
    }
}

async fn write_stream(
    stream: &mut TcpStream,
    bytes: &[u8],
    timeout_duration: Duration,
    cancel: &CancellationToken,
) -> IoOutcome<()> {
    tokio::select! {
        _ = cancel.cancelled() => IoOutcome::Cancelled,
        result = timeout(timeout_duration, stream.write_all(bytes)) => match result {
            Ok(Ok(())) => IoOutcome::Ok(()),
            Ok(Err(error)) => IoOutcome::Io(error),
            Err(_) => IoOutcome::Timeout,
        }
    }
}

pub struct TelnetClient {
    config: TelnetConfig,
    stream: Option<TcpStream>,
    parser: TelnetParser,
    pending_events: VecDeque<TelnetEvent>,
    closed: bool,
}

impl fmt::Debug for TelnetClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TelnetClient")
            .field("host", &self.config.host)
            .field("port", &self.config.port)
            .field("terminal_type", &self.config.terminal_type)
            .field("window_size", &self.parser.window_size())
            .field("peer_echo", &self.parser.peer_echo())
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl TelnetClient {
    pub async fn connect(config: impl Into<TelnetConfig>) -> Result<Self, TransportError> {
        let config = config.into();
        config.validate()?;
        if config.cancel.is_cancelled() {
            return Err(TransportError::Cancelled);
        }
        let target = TcpTarget::new(&config.host, config.port)
            .map_err(|_| TransportError::TelnetInvalidConfig("Telnet 主机或端口无效".to_owned()))?;
        let host = target.host().to_owned();
        let cancel = config.cancel.clone();
        let connect_result = tokio::select! {
            _ = cancel.cancelled() => return Err(TransportError::Cancelled),
            result = timeout(
                config.connect_timeout,
                TcpStream::connect((host.as_str(), config.port)),
            ) => result,
        };
        let socket = match connect_result {
            Ok(Ok(socket)) => socket,
            Ok(Err(error)) => return Err(TransportError::TelnetIo(error.to_string())),
            Err(_) => return Err(TransportError::TelnetTimeout),
        };
        let _ = socket.set_nodelay(true);
        let parser = TelnetParser::new(
            config.terminal_type.clone(),
            config.cols,
            config.rows,
            config.max_buffer_bytes,
        )?;
        Ok(Self {
            config,
            stream: Some(socket),
            parser,
            pending_events: VecDeque::new(),
            closed: false,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn peer_echo(&self) -> bool {
        self.parser.peer_echo()
    }

    pub fn window_size(&self) -> (u16, u16) {
        self.parser.window_size()
    }

    pub fn terminal_type(&self) -> &str {
        &self.config.terminal_type
    }

    pub async fn next_event(&mut self) -> Result<Option<TelnetEvent>, TransportError> {
        loop {
            if !self.closed && self.config.cancel.is_cancelled() {
                self.close();
                return Err(TransportError::Cancelled);
            }
            if let Some(event) = self.pending_events.pop_front() {
                return Ok(Some(event));
            }
            if self.closed {
                return Ok(None);
            }
            let Some(stream) = self.stream.as_mut() else {
                self.closed = true;
                return Ok(None);
            };
            let mut buffer = vec![0_u8; self.config.max_buffer_bytes.clamp(1, READ_CHUNK_BYTES)];
            let outcome = read_stream(
                stream,
                &mut buffer,
                self.config.io_timeout,
                &self.config.cancel,
            )
            .await;
            match outcome {
                IoOutcome::Cancelled => {
                    buffer.zeroize();
                    self.close();
                    return Err(TransportError::Cancelled);
                }
                IoOutcome::Timeout => {
                    buffer.zeroize();
                    self.close();
                    return Err(TransportError::TelnetTimeout);
                }
                IoOutcome::Io(error) => {
                    buffer.zeroize();
                    self.close();
                    return Err(TransportError::TelnetIo(error.to_string()));
                }
                IoOutcome::Ok(0) => {
                    buffer.zeroize();
                    self.stream.take();
                    self.pending_events.clear();
                    self.parser.reset();
                    self.closed = true;
                    return Ok(Some(TelnetEvent::Closed));
                }
                IoOutcome::Ok(read) => {
                    let events = match self.parser.feed(&buffer[..read]) {
                        Ok(events) => events,
                        Err(error) => {
                            buffer.zeroize();
                            self.close();
                            return Err(error);
                        }
                    };
                    buffer.zeroize();
                    let outbound = self.parser.take_outbound();
                    if !outbound.is_empty() {
                        let Some(stream) = self.stream.as_mut() else {
                            self.closed = true;
                            return Ok(None);
                        };
                        let outcome = write_stream(
                            stream,
                            &outbound,
                            self.config.io_timeout,
                            &self.config.cancel,
                        )
                        .await;
                        match outcome {
                            IoOutcome::Ok(()) => {}
                            IoOutcome::Cancelled => {
                                self.close();
                                return Err(TransportError::Cancelled);
                            }
                            IoOutcome::Timeout => {
                                self.close();
                                return Err(TransportError::TelnetTimeout);
                            }
                            IoOutcome::Io(error) => {
                                self.close();
                                return Err(TransportError::TelnetIo(error.to_string()));
                            }
                        }
                    }
                    self.pending_events.extend(events);
                }
            }
        }
    }

    pub async fn send_text(&mut self, text: &str) -> Result<usize, TransportError> {
        self.send_bytes(text.as_bytes()).await
    }

    pub async fn send_bytes(&mut self, data: &[u8]) -> Result<usize, TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if self.config.cancel.is_cancelled() {
            self.close();
            return Err(TransportError::Cancelled);
        }
        if data.len() > self.config.max_buffer_bytes {
            return Err(TransportError::TelnetBufferLimit);
        }
        let escaped_count = data.iter().filter(|byte| **byte == IAC).count();
        let mut encoded = Vec::with_capacity(data.len().saturating_add(escaped_count));
        for &byte in data {
            encoded.push(byte);
            if byte == IAC {
                encoded.push(IAC);
            }
        }
        let outcome = {
            let Some(stream) = self.stream.as_mut() else {
                encoded.zeroize();
                self.closed = true;
                return Err(TransportError::Closed);
            };
            write_stream(
                stream,
                &encoded,
                self.config.io_timeout,
                &self.config.cancel,
            )
            .await
        };
        encoded.zeroize();
        match outcome {
            IoOutcome::Ok(()) => Ok(data.len()),
            IoOutcome::Cancelled => {
                self.close();
                Err(TransportError::Cancelled)
            }
            IoOutcome::Timeout => {
                self.close();
                Err(TransportError::TelnetTimeout)
            }
            IoOutcome::Io(error) => {
                self.close();
                Err(TransportError::TelnetIo(error.to_string()))
            }
        }
    }

    pub async fn resize(&mut self, cols: u16, rows: u16) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if self.config.cancel.is_cancelled() {
            self.close();
            return Err(TransportError::Cancelled);
        }
        validate_dimensions(cols, rows)?;
        let events = self.parser.resize(cols, rows)?;
        self.pending_events.extend(events);
        let outbound = self.parser.take_outbound();
        if outbound.is_empty() {
            return Ok(());
        }
        let outcome = {
            let Some(stream) = self.stream.as_mut() else {
                self.closed = true;
                return Err(TransportError::Closed);
            };
            write_stream(
                stream,
                &outbound,
                self.config.io_timeout,
                &self.config.cancel,
            )
            .await
        };
        match outcome {
            IoOutcome::Ok(()) => Ok(()),
            IoOutcome::Cancelled => {
                self.close();
                Err(TransportError::Cancelled)
            }
            IoOutcome::Timeout => {
                self.close();
                Err(TransportError::TelnetTimeout)
            }
            IoOutcome::Io(error) => {
                self.close();
                Err(TransportError::TelnetIo(error.to_string()))
            }
        }
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.stream.take();
        self.pending_events.clear();
        self.parser.reset();
    }
}

impl Drop for TelnetClient {
    fn drop(&mut self) {
        self.stream.take();
        self.pending_events.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::{sleep, timeout};

    use super::*;

    fn parser() -> TelnetParser {
        TelnetParser::new("xterm-256color", 80, 24, 1024).expect("valid test parser")
    }

    async fn local_listener() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local listener");
        let port = listener.local_addr().expect("listener address").port();
        (listener, port)
    }

    async fn read_exact_bytes(stream: &mut TcpStream, len: usize) -> Vec<u8> {
        let mut bytes = vec![0_u8; len];
        timeout(Duration::from_secs(2), stream.read_exact(&mut bytes))
            .await
            .expect("timed out reading test socket")
            .expect("failed reading test socket");
        bytes
    }

    async fn write_all_bytes(stream: &mut TcpStream, bytes: &[u8]) {
        timeout(Duration::from_secs(2), stream.write_all(bytes))
            .await
            .expect("timed out writing test socket")
            .expect("failed writing test socket");
    }

    #[test]
    fn config_builders_and_validation_enforce_bounds() {
        let cancel = CancellationToken::new();
        let config = TelnetConfig::new("Service.Internal", 2323)
            .with_terminal_type("vt100")
            .with_size(132, 43)
            .with_timeouts(Duration::from_millis(250), Duration::from_millis(500))
            .with_max_buffer_bytes(512)
            .with_cancel(cancel.clone());
        assert_eq!(config.host, "Service.Internal");
        assert_eq!(config.port, 2323);
        assert_eq!(config.terminal_type, "vt100");
        assert_eq!((config.cols, config.rows), (132, 43));
        assert_eq!(config.connect_timeout, Duration::from_millis(250));
        assert_eq!(config.io_timeout, Duration::from_millis(500));
        assert_eq!(config.max_buffer_bytes, 512);
        assert!(!config.cancel.is_cancelled());
        config.validate().expect("valid config");
        let debug = format!("{config:?}");
        assert!(debug.contains("Service.Internal"));
        assert!(debug.contains("vt100"));
        assert!(!debug.contains("cancel"));
        let cloned = TelnetConfig::from(&config);
        assert_eq!(cloned.host, config.host);
        assert_eq!(cloned.max_buffer_bytes, config.max_buffer_bytes);

        assert!(TelnetConfig::default().validate().is_err());
        assert_eq!(
            TelnetConfig::new("", 23).validate().unwrap_err(),
            TransportError::TelnetInvalidConfig("Telnet 主机或端口无效".to_owned())
        );
        assert_eq!(
            TelnetConfig::new("localhost", 0).validate().unwrap_err(),
            TransportError::TelnetInvalidConfig("Telnet 主机或端口无效".to_owned())
        );
        for config in [
            TelnetConfig::new("localhost", 23).with_terminal_type(""),
            TelnetConfig::new("localhost", 23).with_terminal_type("xterm 256color"),
            TelnetConfig::new("localhost", 23).with_terminal_type("a".repeat(65)),
            TelnetConfig::new("localhost", 23).with_size(0, 24),
            TelnetConfig::new("localhost", 23).with_size(80, 0),
            TelnetConfig::new("localhost", 23).with_size(MAX_TELNET_DIMENSION + 1, 24),
            TelnetConfig::new("localhost", 23)
                .with_timeouts(Duration::ZERO, Duration::from_millis(1)),
            TelnetConfig::new("localhost", 23)
                .with_timeouts(Duration::from_secs(3_601), Duration::from_millis(1)),
            TelnetConfig::new("localhost", 23)
                .with_timeouts(Duration::from_millis(1), Duration::ZERO),
            TelnetConfig::new("localhost", 23)
                .with_timeouts(Duration::from_nanos(1), Duration::from_millis(1)),
            TelnetConfig::new("localhost", 23).with_max_buffer_bytes(0),
            TelnetConfig::new("localhost", 23).with_max_buffer_bytes(MAX_TELNET_BUFFER_BYTES + 1),
        ] {
            assert!(matches!(
                config.validate(),
                Err(TransportError::TelnetInvalidConfig(_))
            ));
        }
    }

    #[test]
    fn parser_decodes_data_escaped_iac_and_ansi_text() {
        let mut parser = parser();
        assert_eq!(
            parser.feed(b"\x1b[31mhello ").unwrap(),
            vec![TelnetEvent::Data(b"\x1b[31mhello ".to_vec())]
        );
        assert_eq!(
            parser.feed(&[IAC, IAC]).unwrap(),
            vec![TelnetEvent::Data(vec![IAC])]
        );
        assert_eq!(
            parser.feed(b" world").unwrap(),
            vec![TelnetEvent::Data(b" world".to_vec())]
        );

        let mut split = self::parser();
        assert!(split.feed(&[IAC]).unwrap().is_empty());
        assert_eq!(
            split.feed(&[IAC, b'!']).unwrap(),
            vec![TelnetEvent::Data(vec![IAC, b'!'])]
        );
    }

    #[test]
    fn parser_chunks_data_and_preserves_partial_iac_state() {
        let mut parser = TelnetParser::new("vt100", 80, 24, 4).expect("valid parser");
        let events = parser.feed(b"abcdefghij").unwrap();
        let sizes = events
            .iter()
            .map(|event| match event {
                TelnetEvent::Data(data) => data.len(),
                other => panic!("unexpected event: {other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(sizes, vec![4, 4, 2]);
        let combined = events
            .into_iter()
            .flat_map(|event| match event {
                TelnetEvent::Data(data) => data,
                _ => Vec::new(),
            })
            .collect::<Vec<_>>();
        assert_eq!(combined, b"abcdefghij");

        assert_eq!(
            parser.feed(b"xy\xff").unwrap(),
            vec![TelnetEvent::Data(b"xy".to_vec())]
        );
        assert_eq!(
            parser.feed(&[IAC, b'!']).unwrap(),
            vec![TelnetEvent::Data(vec![IAC, b'!'])]
        );
    }

    #[test]
    fn parser_negotiates_remote_echo_and_sga_without_repeating() {
        let mut parser = parser();
        assert_eq!(
            parser.feed(&[IAC, WILL, TELNET_OPT_ECHO]).unwrap(),
            vec![TelnetEvent::PeerEcho(true)]
        );
        assert!(parser.peer_echo());
        assert_eq!(parser.take_outbound(), vec![IAC, DO, TELNET_OPT_ECHO]);

        assert!(
            parser
                .feed(&[IAC, WILL, TELNET_OPT_ECHO])
                .unwrap()
                .is_empty()
        );
        assert!(parser.take_outbound().is_empty());

        assert!(
            parser
                .feed(&[IAC, WILL, TELNET_OPT_SGA])
                .unwrap()
                .is_empty()
        );
        assert_eq!(parser.take_outbound(), vec![IAC, DO, TELNET_OPT_SGA]);
        assert!(
            parser
                .feed(&[IAC, WILL, TELNET_OPT_SGA])
                .unwrap()
                .is_empty()
        );
        assert!(parser.take_outbound().is_empty());

        assert_eq!(
            parser.feed(&[IAC, WONT, TELNET_OPT_ECHO]).unwrap(),
            vec![TelnetEvent::PeerEcho(false)]
        );
        assert!(!parser.peer_echo());
        assert_eq!(parser.take_outbound(), vec![IAC, DONT, TELNET_OPT_ECHO]);

        assert!(
            parser
                .feed(&[IAC, WONT, TELNET_OPT_ECHO])
                .unwrap()
                .is_empty()
        );
        assert!(parser.take_outbound().is_empty());
        assert!(
            parser
                .feed(&[IAC, DONT, TELNET_OPT_SGA])
                .unwrap()
                .is_empty()
        );
        assert!(parser.take_outbound().is_empty());
    }

    #[test]
    fn parser_negotiates_local_options_and_refuses_unsupported_options() {
        let mut parser = parser();
        let events = parser
            .feed(&[
                IAC,
                DO,
                TELNET_OPT_SGA,
                IAC,
                DO,
                TELNET_OPT_TTYPE,
                IAC,
                DO,
                TELNET_OPT_ECHO,
            ])
            .unwrap();
        assert!(events.is_empty());
        assert_eq!(
            parser.take_outbound(),
            vec![
                IAC,
                WILL,
                TELNET_OPT_SGA,
                IAC,
                WILL,
                TELNET_OPT_TTYPE,
                IAC,
                WONT,
                TELNET_OPT_ECHO,
            ]
        );

        assert!(parser.feed(&[IAC, DO, TELNET_OPT_ECHO]).unwrap().is_empty());
        assert!(parser.take_outbound().is_empty());
        assert!(
            parser
                .feed(&[
                    IAC,
                    DO,
                    TELNET_OPT_SGA,
                    IAC,
                    DO,
                    TELNET_OPT_TTYPE,
                    IAC,
                    WILL,
                    39,
                    IAC,
                    WILL,
                    39,
                ])
                .unwrap()
                .is_empty()
        );
        assert_eq!(parser.take_outbound(), vec![IAC, DONT, 39]);

        assert!(
            parser
                .feed(&[IAC, DONT, TELNET_OPT_SGA, IAC, DONT, TELNET_OPT_SGA])
                .unwrap()
                .is_empty()
        );
        assert_eq!(parser.take_outbound(), vec![IAC, WONT, TELNET_OPT_SGA]);
    }

    #[test]
    fn parser_refusal_state_resets_after_peer_acknowledges() {
        let mut parser = parser();
        assert!(parser.feed(&[IAC, DO, TELNET_OPT_ECHO]).unwrap().is_empty());
        assert_eq!(parser.take_outbound(), vec![IAC, WONT, TELNET_OPT_ECHO]);
        assert!(
            parser
                .feed(&[IAC, DONT, TELNET_OPT_ECHO])
                .unwrap()
                .is_empty()
        );
        assert!(parser.take_outbound().is_empty());
        assert!(parser.feed(&[IAC, DO, TELNET_OPT_ECHO]).unwrap().is_empty());
        assert_eq!(parser.take_outbound(), vec![IAC, WONT, TELNET_OPT_ECHO]);

        assert!(parser.feed(&[IAC, WILL, 39]).unwrap().is_empty());
        assert_eq!(parser.take_outbound(), vec![IAC, DONT, 39]);
        assert!(parser.feed(&[IAC, WONT, 39]).unwrap().is_empty());
        assert!(parser.take_outbound().is_empty());
        assert!(parser.feed(&[IAC, WILL, 39]).unwrap().is_empty());
        assert_eq!(parser.take_outbound(), vec![IAC, DONT, 39]);
    }

    #[test]
    fn parser_sends_initial_naws_and_resizes_with_escaping() {
        let mut parser = TelnetParser::new("xterm", 255, 300, 1024).expect("valid parser");
        assert_eq!(
            parser.feed(&[IAC, DO, TELNET_OPT_NAWS]).unwrap(),
            vec![TelnetEvent::WindowSize {
                cols: 255,
                rows: 300,
            }]
        );
        assert_eq!(
            parser.take_outbound(),
            vec![
                IAC,
                WILL,
                TELNET_OPT_NAWS,
                IAC,
                SB,
                TELNET_OPT_NAWS,
                0x00,
                IAC,
                IAC,
                0x01,
                0x2C,
                IAC,
                SE,
            ]
        );

        assert_eq!(
            parser.resize(120, 50).unwrap(),
            vec![TelnetEvent::WindowSize {
                cols: 120,
                rows: 50
            }]
        );
        assert_eq!(
            parser.take_outbound(),
            vec![IAC, SB, TELNET_OPT_NAWS, 0x00, 120, 0x00, 50, IAC, SE,]
        );

        assert!(
            parser
                .feed(&[IAC, DONT, TELNET_OPT_NAWS])
                .unwrap()
                .is_empty()
        );
        assert_eq!(parser.take_outbound(), vec![IAC, WONT, TELNET_OPT_NAWS]);
        assert!(parser.resize(90, 30).unwrap().is_empty());
        assert!(parser.take_outbound().is_empty());
        assert_eq!(parser.window_size(), (90, 30));
    }

    #[test]
    fn parser_applies_resize_before_naws_activation() {
        let mut parser = parser();
        assert!(parser.resize(132, 43).unwrap().is_empty());
        assert!(parser.take_outbound().is_empty());
        assert_eq!(
            parser.feed(&[IAC, DO, TELNET_OPT_NAWS]).unwrap(),
            vec![TelnetEvent::WindowSize {
                cols: 132,
                rows: 43
            }]
        );
        assert_eq!(
            parser.take_outbound(),
            vec![
                IAC,
                WILL,
                TELNET_OPT_NAWS,
                IAC,
                SB,
                TELNET_OPT_NAWS,
                0x00,
                132,
                0x00,
                43,
                IAC,
                SE,
            ]
        );
        assert!(matches!(
            parser.resize(0, 24),
            Err(TransportError::TelnetInvalidConfig(_))
        ));
        assert_eq!(parser.window_size(), (132, 43));
    }

    #[test]
    fn parser_answers_ttype_requests_and_parses_escaped_subnegotiation() {
        let mut parser = parser();
        let packet = [IAC, SB, TELNET_OPT_TTYPE, TTYPE_SEND, IAC, SE];
        assert!(
            parser
                .feed(&[IAC, DO, TELNET_OPT_TTYPE])
                .unwrap()
                .is_empty()
        );
        assert_eq!(parser.take_outbound(), vec![IAC, WILL, TELNET_OPT_TTYPE]);
        assert!(parser.feed(&packet[..3]).unwrap().is_empty());
        assert!(parser.take_outbound().is_empty());
        assert_eq!(
            parser.feed(&packet[3..]).unwrap(),
            vec![TelnetEvent::Subnegotiation {
                option: TELNET_OPT_TTYPE,
                payload: vec![TTYPE_SEND],
            }]
        );
        let mut expected = vec![IAC, SB, TELNET_OPT_TTYPE, TTYPE_IS];
        expected.extend_from_slice(b"xterm-256color");
        expected.extend_from_slice(&[IAC, SE]);
        assert_eq!(parser.take_outbound(), expected);

        assert_eq!(
            parser
                .feed(&[IAC, SB, TELNET_OPT_TTYPE, TTYPE_SEND, 0, IAC, SE])
                .unwrap(),
            vec![TelnetEvent::Subnegotiation {
                option: TELNET_OPT_TTYPE,
                payload: vec![TTYPE_SEND, 0],
            }]
        );
        assert!(parser.take_outbound().is_empty());
        assert!(
            parser
                .feed(&[IAC, DONT, TELNET_OPT_TTYPE])
                .unwrap()
                .is_empty()
        );
        assert_eq!(parser.take_outbound(), vec![IAC, WONT, TELNET_OPT_TTYPE]);
        assert_eq!(
            parser.feed(&packet).unwrap(),
            vec![TelnetEvent::Subnegotiation {
                option: TELNET_OPT_TTYPE,
                payload: vec![TTYPE_SEND],
            }]
        );
        assert!(parser.take_outbound().is_empty());

        let mut unnegotiated = self::parser();
        assert_eq!(
            unnegotiated.feed(&packet).unwrap(),
            vec![TelnetEvent::Subnegotiation {
                option: TELNET_OPT_TTYPE,
                payload: vec![TTYPE_SEND],
            }]
        );
        assert!(unnegotiated.take_outbound().is_empty());

        assert_eq!(
            parser
                .feed(&[IAC, SB, 99, 5, IAC, IAC, 7, IAC, SE])
                .unwrap(),
            vec![TelnetEvent::Subnegotiation {
                option: 99,
                payload: vec![5, IAC, 7],
            }]
        );
    }

    #[test]
    fn parser_validates_inbound_naws_length_and_dimensions() {
        let mut parser = parser();
        assert_eq!(
            parser
                .feed(&[IAC, SB, TELNET_OPT_NAWS, 0, IAC, IAC, 0, 40, IAC, SE])
                .unwrap(),
            vec![TelnetEvent::Subnegotiation {
                option: TELNET_OPT_NAWS,
                payload: vec![0, IAC, 0, 40],
            }]
        );
        assert_eq!(parser.window_size(), (80, 24));

        let invalid_packets: &[&[u8]] = &[
            &[IAC, SB, TELNET_OPT_NAWS, 0, 80, IAC, SE],
            &[IAC, SB, TELNET_OPT_NAWS, 0, 0, 0, 24, IAC, SE],
            &[IAC, SB, TELNET_OPT_NAWS, 0x03, 0xE9, 0, 24, IAC, SE],
            &[IAC, SB, TELNET_OPT_NAWS, 0, 80, 0x03, 0xE9, IAC, SE],
        ];
        for packet in invalid_packets {
            let mut invalid = self::parser();
            assert!(matches!(
                invalid.feed(packet),
                Err(TransportError::TelnetProtocol(_))
            ));
            assert_eq!(invalid.window_size(), (80, 24));
        }
    }

    #[test]
    fn parser_rejects_malformed_iac_sequences() {
        let cases: &[&[u8]] = &[
            &[IAC, SE],
            &[IAC, 200],
            &[IAC, DO, IAC],
            &[IAC, WILL, IAC],
            &[IAC, SB, IAC],
            &[IAC, SB, 99, b'x', IAC, WILL],
        ];
        for case in cases {
            let mut parser = parser();
            assert!(matches!(
                parser.feed(case),
                Err(TransportError::TelnetProtocol(_))
            ));
        }
    }

    #[test]
    fn parser_enforces_subnegotiation_size_limit() {
        let max_payload = vec![b'a'; MAX_TELNET_SUBNEGOTIATION_BYTES];
        let mut packet = vec![IAC, SB, 99];
        packet.extend_from_slice(&max_payload);
        packet.extend_from_slice(&[IAC, SE]);
        let mut parser = parser();
        assert_eq!(
            parser.feed(&packet).unwrap(),
            vec![TelnetEvent::Subnegotiation {
                option: 99,
                payload: max_payload,
            }]
        );

        let mut oversized_packet = vec![IAC, SB, 99];
        oversized_packet.resize(3 + MAX_TELNET_SUBNEGOTIATION_BYTES + 1, b'a');
        oversized_packet.extend_from_slice(&[IAC, SE]);
        let mut oversized = self::parser();
        assert!(matches!(
            oversized.feed(&oversized_packet),
            Err(TransportError::TelnetProtocol(_))
        ));
    }

    #[test]
    fn parser_caps_server_driven_control_replies() {
        let mut parser = parser();
        let mut input = Vec::new();
        for _ in 0..(MAX_TELNET_NEGOTIATION_MESSAGES / 2) {
            input.extend_from_slice(&[IAC, DO, TELNET_OPT_SGA]);
            input.extend_from_slice(&[IAC, DONT, TELNET_OPT_SGA]);
        }
        assert!(parser.feed(&input).unwrap().is_empty());
        let outbound = parser.take_outbound();
        assert_eq!(outbound.len(), MAX_TELNET_NEGOTIATION_MESSAGES * 3);
        let (messages, remainder) = outbound.as_chunks::<3>();
        assert!(remainder.is_empty());
        for (index, message) in messages.iter().enumerate() {
            let command = if index % 2 == 0 { WILL } else { WONT };
            assert_eq!(message, &[IAC, command, TELNET_OPT_SGA]);
        }
        assert!(matches!(
            parser.feed(&[IAC, DO, TELNET_OPT_SGA]),
            Err(TransportError::TelnetProtocol(_))
        ));

        let request = [IAC, SB, TELNET_OPT_TTYPE, TTYPE_SEND, IAC, SE];
        let mut separate_parser = self::parser();
        assert!(
            separate_parser
                .feed(&[IAC, DO, TELNET_OPT_TTYPE])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            separate_parser.take_outbound(),
            vec![IAC, WILL, TELNET_OPT_TTYPE]
        );
        let mut remaining = Vec::new();
        for _ in 0..(MAX_TELNET_NEGOTIATION_MESSAGES / 2 - 1) {
            remaining.extend_from_slice(&[IAC, DO, TELNET_OPT_SGA]);
            remaining.extend_from_slice(&[IAC, DONT, TELNET_OPT_SGA]);
        }
        remaining.extend_from_slice(&[IAC, DO, TELNET_OPT_SGA]);
        assert!(separate_parser.feed(&remaining).unwrap().is_empty());
        assert!(separate_parser.take_outbound().len() == (MAX_TELNET_NEGOTIATION_MESSAGES - 1) * 3);
        assert_eq!(
            separate_parser.feed(&request).unwrap(),
            vec![TelnetEvent::Subnegotiation {
                option: TELNET_OPT_TTYPE,
                payload: vec![TTYPE_SEND],
            }]
        );
        assert!(separate_parser.take_outbound().starts_with(&[
            IAC,
            SB,
            TELNET_OPT_TTYPE,
            TTYPE_IS
        ]));

        let mut ttype_parser = self::parser();
        assert!(
            ttype_parser
                .feed(&[IAC, DO, TELNET_OPT_TTYPE])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ttype_parser.take_outbound(),
            vec![IAC, WILL, TELNET_OPT_TTYPE]
        );
        let requests = request.repeat(MAX_TELNET_SUBNEGOTIATION_REPLIES);
        let events = ttype_parser.feed(&requests).unwrap();
        assert_eq!(events.len(), MAX_TELNET_SUBNEGOTIATION_REPLIES);
        let mut response = vec![IAC, SB, TELNET_OPT_TTYPE, TTYPE_IS];
        response.extend_from_slice(b"xterm-256color");
        response.extend_from_slice(&[IAC, SE]);
        let replies = ttype_parser.take_outbound();
        assert_eq!(
            replies.len(),
            response.len() * MAX_TELNET_SUBNEGOTIATION_REPLIES
        );
        for reply in replies.chunks_exact(response.len()) {
            assert_eq!(reply, response);
        }
        assert!(matches!(
            ttype_parser.feed(&request),
            Err(TransportError::TelnetProtocol(_))
        ));
    }

    #[test]
    fn parser_reset_clears_partial_state_and_negotiation() {
        let mut parser = parser();
        assert_eq!(
            parser.feed(&[IAC, WILL, TELNET_OPT_ECHO]).unwrap(),
            vec![TelnetEvent::PeerEcho(true)]
        );
        let _ = parser.take_outbound();
        assert!(parser.feed(&[IAC, SB, 99, b'x']).unwrap().is_empty());
        parser.reset();
        assert!(!parser.peer_echo());
        assert_eq!(parser.window_size(), (80, 24));
        assert!(parser.take_outbound().is_empty());
        assert_eq!(
            parser.feed(b"ok").unwrap(),
            vec![TelnetEvent::Data(b"ok".to_vec())]
        );
        assert_eq!(
            parser.feed(&[IAC, DO, TELNET_OPT_NAWS]).unwrap(),
            vec![TelnetEvent::WindowSize { cols: 80, rows: 24 }]
        );
    }

    #[test]
    fn telnet_error_codes_are_stable() {
        assert_eq!(
            TransportError::TelnetProtocol("bad".to_owned()).code(),
            "TELNET_PROTOCOL_ERROR"
        );
        assert_eq!(
            TransportError::TelnetInvalidConfig("bad".to_owned()).code(),
            "TELNET_INVALID_CONFIG"
        );
        assert_eq!(TransportError::TelnetTimeout.code(), "TELNET_TIMEOUT");
        assert_eq!(
            TransportError::TelnetBufferLimit.code(),
            "TELNET_BUFFER_LIMIT"
        );
        assert_eq!(
            TransportError::TelnetIo("bad".to_owned()).code(),
            "TELNET_IO_ERROR"
        );
    }

    #[tokio::test]
    async fn client_rejects_invalid_and_cancelled_configs() {
        let invalid = TelnetClient::connect(TelnetConfig::new("", 23)).await;
        assert!(matches!(
            invalid,
            Err(TransportError::TelnetInvalidConfig(_))
        ));

        let cancel = CancellationToken::new();
        cancel.cancel();
        let cancelled =
            TelnetClient::connect(TelnetConfig::new("127.0.0.1", 23).with_cancel(cancel)).await;
        assert!(matches!(cancelled, Err(TransportError::Cancelled)));
    }

    #[tokio::test]
    async fn client_negotiates_and_exchanges_data_end_to_end() {
        let (listener, port) = local_listener().await;
        let mut initial = Vec::new();
        initial.extend_from_slice(&[IAC, WILL, TELNET_OPT_ECHO]);
        initial.extend_from_slice(&[IAC, WILL, TELNET_OPT_SGA]);
        initial.extend_from_slice(&[IAC, DO, TELNET_OPT_TTYPE]);
        initial.extend_from_slice(&[IAC, DO, TELNET_OPT_NAWS]);
        initial.extend_from_slice(b"login: ");
        let expected_hello = vec![
            IAC,
            DO,
            TELNET_OPT_ECHO,
            IAC,
            DO,
            TELNET_OPT_SGA,
            IAC,
            WILL,
            TELNET_OPT_TTYPE,
            IAC,
            WILL,
            TELNET_OPT_NAWS,
            IAC,
            SB,
            TELNET_OPT_NAWS,
            0x00,
            80,
            0x00,
            24,
            IAC,
            SE,
        ];
        let mut expected_ttype = vec![IAC, SB, TELNET_OPT_TTYPE, TTYPE_IS];
        expected_ttype.extend_from_slice(b"xterm-256color");
        expected_ttype.extend_from_slice(&[IAC, SE]);
        let expected_resize = vec![IAC, SB, TELNET_OPT_NAWS, 0x00, 255, 255, 0x00, 40, IAC, SE];

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept client");
            write_all_bytes(&mut socket, &initial).await;
            assert_eq!(
                read_exact_bytes(&mut socket, expected_hello.len()).await,
                expected_hello
            );
            write_all_bytes(
                &mut socket,
                &[IAC, SB, TELNET_OPT_TTYPE, TTYPE_SEND, IAC, SE],
            )
            .await;
            assert_eq!(
                read_exact_bytes(&mut socket, expected_ttype.len()).await,
                expected_ttype
            );
            assert_eq!(
                read_exact_bytes(&mut socket, expected_resize.len()).await,
                expected_resize
            );
            assert_eq!(read_exact_bytes(&mut socket, 4).await, b"ping");
            assert_eq!(
                read_exact_bytes(&mut socket, 5).await,
                vec![IAC, IAC, 0xFE, b'\r', b'\n']
            );
            let mut response = b"pong\r\n".to_vec();
            response.extend_from_slice(&[IAC, IAC]);
            write_all_bytes(&mut socket, &response).await;
            let _ = socket.shutdown().await;
        });

        let config = TelnetConfig::new("127.0.0.1", port)
            .with_terminal_type("xterm-256color")
            .with_size(80, 24)
            .with_timeouts(Duration::from_secs(1), Duration::from_secs(2));
        let mut client = TelnetClient::connect(&config).await.expect("connect");
        assert_eq!(client.terminal_type(), "xterm-256color");
        assert_eq!(client.window_size(), (80, 24));
        assert!(!client.peer_echo());

        let mut prompt = Vec::new();
        let mut saw_echo = false;
        let mut saw_window = false;
        while prompt != b"login: " {
            match client.next_event().await.expect("next event") {
                Some(TelnetEvent::PeerEcho(true)) => {
                    assert!(!saw_echo);
                    saw_echo = true;
                }
                Some(TelnetEvent::WindowSize { cols: 80, rows: 24 }) => {
                    assert!(!saw_window);
                    saw_window = true;
                }
                Some(TelnetEvent::Data(chunk)) => {
                    prompt.extend_from_slice(&chunk);
                    assert!(prompt.len() <= b"login: ".len());
                }
                other => panic!("unexpected event while reading prompt: {other:?}"),
            }
        }
        assert!(saw_echo);
        assert!(saw_window);
        assert!(client.peer_echo());

        assert_eq!(
            client.next_event().await.expect("ttype event"),
            Some(TelnetEvent::Subnegotiation {
                option: TELNET_OPT_TTYPE,
                payload: vec![TTYPE_SEND],
            })
        );

        client.resize(255, 40).await.expect("resize");
        assert_eq!(client.window_size(), (255, 40));
        assert_eq!(
            client.next_event().await.expect("resize event"),
            Some(TelnetEvent::WindowSize {
                cols: 255,
                rows: 40,
            })
        );

        assert_eq!(client.send_text("ping").await.expect("send text"), 4);
        assert_eq!(
            client
                .send_bytes(&[IAC, 0xFE, b'\r', b'\n'])
                .await
                .expect("send bytes"),
            4
        );

        let mut received = Vec::new();
        let closed = loop {
            match client.next_event().await.expect("server response") {
                Some(TelnetEvent::Data(chunk)) => received.extend_from_slice(&chunk),
                Some(TelnetEvent::Closed) => break true,
                None => break false,
                other => panic!("unexpected event after input: {other:?}"),
            }
        };
        assert!(closed);
        assert_eq!(received, b"pong\r\n\xff");
        assert!(client.is_closed());
        assert_eq!(client.next_event().await.expect("closed"), None);

        timeout(Duration::from_secs(2), server)
            .await
            .expect("server task timed out")
            .expect("server task failed");
    }

    #[tokio::test]
    async fn client_times_out_and_closes_pending_read() {
        let (listener, port) = local_listener().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept client");
            let mut byte = [0_u8; 1];
            let read = socket.read(&mut byte).await.expect("read until close");
            assert_eq!(read, 0);
        });
        let config = TelnetConfig::new("127.0.0.1", port)
            .with_timeouts(Duration::from_secs(1), Duration::from_millis(50));
        let mut client = TelnetClient::connect(&config).await.expect("connect");
        assert_eq!(
            client.next_event().await.unwrap_err(),
            TransportError::TelnetTimeout
        );
        assert!(client.is_closed());
        timeout(Duration::from_secs(2), server)
            .await
            .expect("server task timed out")
            .expect("server task failed");
    }

    #[tokio::test]
    async fn client_cancellation_interrupts_pending_read() {
        let (listener, port) = local_listener().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept client");
            let mut byte = [0_u8; 1];
            let read = socket.read(&mut byte).await.expect("read until close");
            assert_eq!(read, 0);
        });
        let cancel = CancellationToken::new();
        let config = TelnetConfig::new("127.0.0.1", port)
            .with_cancel(cancel.clone())
            .with_timeouts(Duration::from_secs(1), Duration::from_secs(2));
        let mut client = TelnetClient::connect(&config).await.expect("connect");
        let trigger = cancel.clone();
        let canceller = tokio::spawn(async move {
            sleep(Duration::from_millis(50)).await;
            trigger.cancel();
        });
        assert_eq!(
            client.next_event().await.unwrap_err(),
            TransportError::Cancelled
        );
        assert!(client.is_closed());
        canceller.await.expect("canceller task");
        timeout(Duration::from_secs(2), server)
            .await
            .expect("server task timed out")
            .expect("server task failed");
    }

    #[tokio::test]
    async fn client_protocol_error_closes_connection() {
        let (listener, port) = local_listener().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept client");
            write_all_bytes(&mut socket, &[IAC, SE]).await;
            let mut byte = [0_u8; 1];
            let read = socket.read(&mut byte).await.expect("read until close");
            assert_eq!(read, 0);
        });
        let config = TelnetConfig::new("127.0.0.1", port);
        let mut client = TelnetClient::connect(&config).await.expect("connect");
        assert!(matches!(
            client.next_event().await,
            Err(TransportError::TelnetProtocol(_))
        ));
        assert!(client.is_closed());
        assert_eq!(
            client.send_text("x").await.unwrap_err(),
            TransportError::Closed
        );
        timeout(Duration::from_secs(2), server)
            .await
            .expect("server task timed out")
            .expect("server task failed");
    }

    #[tokio::test]
    async fn client_enforces_outbound_buffer_limit_and_closed_state() {
        let (listener, port) = local_listener().await;
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept client");
            assert_eq!(read_exact_bytes(&mut socket, 4).await, vec![1, 2, 3, 4]);
            let mut byte = [0_u8; 1];
            let read = socket.read(&mut byte).await.expect("read until close");
            assert_eq!(read, 0);
        });
        let config = TelnetConfig::new("127.0.0.1", port)
            .with_timeouts(Duration::from_secs(1), Duration::from_secs(2))
            .with_max_buffer_bytes(4);
        let mut client = TelnetClient::connect(&config).await.expect("connect");
        assert_eq!(
            client.send_bytes(&[1, 2, 3, 4, 5]).await.unwrap_err(),
            TransportError::TelnetBufferLimit
        );
        assert!(!client.is_closed());
        assert_eq!(
            client.send_bytes(&[1, 2, 3, 4]).await.expect("send bytes"),
            4
        );
        client.close();
        assert!(client.is_closed());
        assert_eq!(
            client.send_bytes(&[1]).await.unwrap_err(),
            TransportError::Closed
        );
        assert_eq!(
            client.send_text("x").await.unwrap_err(),
            TransportError::Closed
        );
        assert_eq!(
            client.resize(80, 24).await.unwrap_err(),
            TransportError::Closed
        );
        assert_eq!(client.next_event().await.expect("closed events"), None);
        timeout(Duration::from_secs(2), server)
            .await
            .expect("server task timed out")
            .expect("server task failed");
    }
}

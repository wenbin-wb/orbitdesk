use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use des::cipher::{Block, BlockCipherEncrypt, KeyInit};
use des::{Des, weak_key_test};
use flate2::{Decompress, FlushDecompress, Status as FlateStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;
use zeroize::{Zeroize, Zeroizing};

use crate::connector::{DirectTcpIpConnector, TunnelStream};
use crate::error::TransportError;
use crate::ssh::SecretText;
use crate::target::TcpTarget;

const RFB_MIN_MINOR: u32 = 3;
const RFB_MAX_MINOR: u32 = 8;
const MAX_SERVER_NAME_BYTES: u32 = 4_096;
pub const MAX_VNC_CUT_TEXT_BYTES: usize = 1024 * 1024;
const MAX_FRAMEBUFFER_DIMENSION: u16 = 16_384;
const MAX_FRAMEBUFFER_BYTES: usize = 64 * 1024 * 1024;
const MAX_CURSOR_DIMENSION: u16 = 512;
const ZRLE_TILE_SIZE: usize = 64;
const ZRLE_CPIXEL_BYTES: usize = 3;
const HEXTILE_TILE_SIZE: usize = 16;

const ENCODING_RAW: i32 = 0;
const ENCODING_COPY_RECT: i32 = 1;
const ENCODING_HEXTILE: i32 = 5;
const ENCODING_ZRLE: i32 = 16;
const ENCODING_DESKTOP_SIZE: i32 = -223;
const ENCODING_RICH_CURSOR: i32 = -239;

const CLIENT_CUT_TEXT_MESSAGE: u8 = 6;
const SERVER_CUT_TEXT_MESSAGE: u8 = 3;

const HEXTILE_RAW: u8 = 1;
const HEXTILE_BACKGROUND: u8 = 2;
const HEXTILE_FOREGROUND: u8 = 4;
const HEXTILE_SUBRECTS: u8 = 8;
const HEXTILE_COLOURED: u8 = 16;

const SECURITY_INVALID: u8 = 0;
const SECURITY_NONE: u8 = 1;
const SECURITY_VNC_AUTH: u8 = 2;
const MAX_AUTH_REASON_CHARS: usize = 512;

#[derive(Debug, thiserror::Error)]
pub enum VncError {
    #[error("VNC is closed")]
    Closed,
    #[error("VNC operation was cancelled")]
    Cancelled,
    #[error("VNC operation timed out")]
    Timeout,
    #[error("invalid VNC configuration: {0}")]
    InvalidConfig(String),
    #[error("invalid VNC protocol data: {0}")]
    Protocol(String),
    #[error("unsupported VNC protocol version {0}")]
    UnsupportedVersion(String),
    #[error("unsupported VNC security type {0}")]
    UnsupportedSecurity(u8),
    #[error("VNC authentication failed: {0}")]
    AuthenticationFailed(String),
    #[error("unsupported VNC encoding {0}")]
    UnsupportedEncoding(i32),
    #[error("VNC framebuffer update exceeds safety limit")]
    FrameTooLarge,
    #[error("VNC clipboard text is empty")]
    EmptyClipboard,
    #[error("VNC clipboard text exceeds the maximum size")]
    ClipboardTooLarge,
    #[error("VNC clipboard text contains characters that cannot be encoded as ISO-8859-1")]
    UnsupportedClipboardEncoding,
    #[error("VNC session is not connected")]
    NotConnected,
    #[error("VNC I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("VNC tunnel failed: {0}")]
    Tunnel(#[from] TransportError),
    #[error("VNC runtime unavailable: {0}")]
    Runtime(String),
}

#[derive(Clone)]
pub struct VncConfig {
    pub host: String,
    pub port: u16,
    pub connect_timeout: Duration,
    pub io_timeout: Duration,
    pub max_framebuffer_bytes: usize,
    pub password: Option<SecretText>,
}

impl fmt::Debug for VncConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VncConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("connect_timeout", &self.connect_timeout)
            .field("io_timeout", &self.io_timeout)
            .field("max_framebuffer_bytes", &self.max_framebuffer_bytes)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

impl PartialEq for VncConfig {
    fn eq(&self, other: &Self) -> bool {
        self.host == other.host
            && self.port == other.port
            && self.connect_timeout == other.connect_timeout
            && self.io_timeout == other.io_timeout
            && self.max_framebuffer_bytes == other.max_framebuffer_bytes
            && self.password.as_ref().map(SecretText::expose)
                == other.password.as_ref().map(SecretText::expose)
    }
}

impl Eq for VncConfig {}

impl VncConfig {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            connect_timeout: Duration::from_secs(10),
            io_timeout: Duration::from_secs(10),
            max_framebuffer_bytes: MAX_FRAMEBUFFER_BYTES,
            password: None,
        }
    }

    pub fn with_password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(SecretText::new(password));
        self
    }

    pub fn without_password(mut self) -> Self {
        self.password = None;
        self
    }

    pub fn target(&self) -> Result<TcpTarget, VncError> {
        let host = self.host.trim();
        if host.is_empty()
            || host.len() > 255
            || host
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(VncError::InvalidConfig(
                "host must be 1-255 characters without whitespace or control characters".to_owned(),
            ));
        }
        if self.port == 0 {
            return Err(VncError::InvalidConfig(
                "port must be between 1 and 65535".to_owned(),
            ));
        }
        TcpTarget::new(host, self.port).map_err(|_| {
            VncError::InvalidConfig(
                "host must be a valid IPv4 address, IPv6 address, or domain name".to_owned(),
            )
        })
    }

    pub fn validate(&self) -> Result<(), VncError> {
        let _target = self.target()?;
        self.validate_transport_options()
    }

    fn validate_transport_options(&self) -> Result<(), VncError> {
        if self.connect_timeout.is_zero() || self.io_timeout.is_zero() {
            return Err(VncError::InvalidConfig(
                "timeouts must be greater than zero".to_owned(),
            ));
        }
        if !(1024..=MAX_FRAMEBUFFER_BYTES).contains(&self.max_framebuffer_bytes) {
            return Err(VncError::InvalidConfig(format!(
                "max framebuffer size must be between 1024 and {MAX_FRAMEBUFFER_BYTES} bytes"
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VncPixelFormat {
    pub bits_per_pixel: u8,
    pub depth: u8,
    pub big_endian: bool,
    pub true_colour: bool,
    pub red_max: u16,
    pub green_max: u16,
    pub blue_max: u16,
    pub red_shift: u8,
    pub green_shift: u8,
    pub blue_shift: u8,
}

impl VncPixelFormat {
    pub const fn rgbx8888_little_endian() -> Self {
        Self {
            bits_per_pixel: 32,
            depth: 24,
            big_endian: false,
            true_colour: true,
            red_max: 255,
            green_max: 255,
            blue_max: 255,
            red_shift: 16,
            green_shift: 8,
            blue_shift: 0,
        }
    }

    fn parse(bytes: &[u8; 16]) -> Self {
        Self {
            bits_per_pixel: bytes[0],
            depth: bytes[1],
            big_endian: bytes[2] != 0,
            true_colour: bytes[3] != 0,
            red_max: u16::from_be_bytes([bytes[4], bytes[5]]),
            green_max: u16::from_be_bytes([bytes[6], bytes[7]]),
            blue_max: u16::from_be_bytes([bytes[8], bytes[9]]),
            red_shift: bytes[10],
            green_shift: bytes[11],
            blue_shift: bytes[12],
        }
    }

    fn encode(self) -> [u8; 16] {
        let red = self.red_max.to_be_bytes();
        let green = self.green_max.to_be_bytes();
        let blue = self.blue_max.to_be_bytes();
        [
            self.bits_per_pixel,
            self.depth,
            u8::from(self.big_endian),
            u8::from(self.true_colour),
            red[0],
            red[1],
            green[0],
            green[1],
            blue[0],
            blue[1],
            self.red_shift,
            self.green_shift,
            self.blue_shift,
            0,
            0,
            0,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VncFrameBuffer {
    width: u16,
    height: u16,
    rgba: Vec<u8>,
}

impl VncFrameBuffer {
    fn new(width: u16, height: u16, max_bytes: usize) -> Result<Self, VncError> {
        if width == 0
            || height == 0
            || width > MAX_FRAMEBUFFER_DIMENSION
            || height > MAX_FRAMEBUFFER_DIMENSION
        {
            return Err(VncError::FrameTooLarge);
        }
        let length = usize::from(width)
            .checked_mul(usize::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(VncError::FrameTooLarge)?;
        if length > max_bytes {
            return Err(VncError::FrameTooLarge);
        }
        Ok(Self {
            width,
            height,
            rgba: vec![0; length],
        })
    }

    pub const fn width(&self) -> u16 {
        self.width
    }

    pub const fn height(&self) -> u16 {
        self.height
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    fn validate_rect(&self, x: u16, y: u16, width: u16, height: u16) -> Result<(), VncError> {
        let right = u32::from(x).saturating_add(u32::from(width));
        let bottom = u32::from(y).saturating_add(u32::from(height));
        if width == 0
            || height == 0
            || right > u32::from(self.width)
            || bottom > u32::from(self.height)
        {
            return Err(VncError::Protocol(
                "framebuffer rectangle is outside the screen".to_owned(),
            ));
        }
        Ok(())
    }

    fn write_rgbx_rect(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        bytes: &[u8],
    ) -> Result<(), VncError> {
        self.validate_rect(x, y, width, height)?;
        let expected = usize::from(width)
            .checked_mul(usize::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(VncError::FrameTooLarge)?;
        if bytes.len() != expected {
            return Err(VncError::Protocol(
                "raw pixel payload has an unexpected length".to_owned(),
            ));
        }
        let screen_width = usize::from(self.width);
        let row_bytes = usize::from(width) * 4;
        for row in 0..usize::from(height) {
            let destination_row = (usize::from(y) + row) * screen_width * 4 + usize::from(x) * 4;
            let source_row = row * row_bytes;
            for column in 0..usize::from(width) {
                let source = source_row + column * 4;
                let destination = destination_row + column * 4;
                self.rgba[destination] = bytes[source + 2];
                self.rgba[destination + 1] = bytes[source + 1];
                self.rgba[destination + 2] = bytes[source];
                self.rgba[destination + 3] = 255;
            }
        }
        Ok(())
    }

    fn fill_rgbx_rect(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        pixel: [u8; 4],
    ) -> Result<(), VncError> {
        self.validate_rect(x, y, width, height)?;
        let screen_width = usize::from(self.width);
        let row_bytes = usize::from(width) * 4;
        let rgba = [pixel[2], pixel[1], pixel[0], 255];
        for row in 0..usize::from(height) {
            let start = (usize::from(y) + row) * screen_width * 4 + usize::from(x) * 4;
            let end = start + row_bytes;
            for destination in self.rgba[start..end].as_chunks_mut::<4>().0 {
                destination.copy_from_slice(&rgba);
            }
        }
        Ok(())
    }

    fn copy_rect(
        &mut self,
        source_x: u16,
        source_y: u16,
        destination_x: u16,
        destination_y: u16,
        width: u16,
        height: u16,
    ) -> Result<(), VncError> {
        self.validate_rect(source_x, source_y, width, height)?;
        self.validate_rect(destination_x, destination_y, width, height)?;
        let screen_width = usize::from(self.width);
        let row_bytes = usize::from(width) * 4;
        let mut temporary = Vec::with_capacity(row_bytes * usize::from(height));
        for row in 0..usize::from(height) {
            let start =
                (usize::from(source_y) + row) * screen_width * 4 + usize::from(source_x) * 4;
            temporary.extend_from_slice(&self.rgba[start..start + row_bytes]);
        }
        for row in 0..usize::from(height) {
            let start = (usize::from(destination_y) + row) * screen_width * 4
                + usize::from(destination_x) * 4;
            let source = row * row_bytes;
            self.rgba[start..start + row_bytes]
                .copy_from_slice(&temporary[source..source + row_bytes]);
        }
        Ok(())
    }

    fn resize(&mut self, width: u16, height: u16, max_bytes: usize) -> Result<(), VncError> {
        *self = Self::new(width, height, max_bytes)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VncServerInfo {
    pub width: u16,
    pub height: u16,
    pub name: String,
    pub pixel_format: VncPixelFormat,
    pub negotiated_version: (u32, u32),
}

#[derive(Clone, PartialEq, Eq)]
pub struct VncCursor {
    pub hot_x: u16,
    pub hot_y: u16,
    pub width: u16,
    pub height: u16,
    rgba: Vec<u8>,
}

impl fmt::Debug for VncCursor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VncCursor")
            .field("hot_x", &self.hot_x)
            .field("hot_y", &self.hot_y)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl VncCursor {
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VncUpdateStats {
    pub rectangles: usize,
    pub raw_rectangles: usize,
    pub copied_rectangles: usize,
    pub hextile_rectangles: usize,
    pub zrle_rectangles: usize,
    pub cursor_rectangles: usize,
    pub resized: bool,
}

#[derive(Clone)]
pub struct VncCutText {
    payload: Zeroizing<Vec<u8>>,
}

impl VncCutText {
    pub fn encode(text: &str) -> Result<Self, VncError> {
        let mut payload = Zeroizing::new(Vec::new());
        for character in text.chars() {
            if payload.len() >= MAX_VNC_CUT_TEXT_BYTES {
                return Err(VncError::ClipboardTooLarge);
            }
            let byte = u8::try_from(u32::from(character))
                .map_err(|_| VncError::UnsupportedClipboardEncoding)?;
            payload.push(byte);
        }
        Ok(Self { payload })
    }

    pub fn len(&self) -> usize {
        self.payload.len()
    }

    pub fn is_empty(&self) -> bool {
        self.payload.is_empty()
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.payload.as_slice()
    }
}

impl fmt::Debug for VncCutText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("VncCutText([REDACTED])")
    }
}

impl PartialEq for VncCutText {
    fn eq(&self, other: &Self) -> bool {
        self.payload.as_slice() == other.payload.as_slice()
    }
}

impl Eq for VncCutText {}

pub struct VncSession {
    stream: Box<dyn TunnelStream>,
    connector: Option<Arc<dyn DirectTcpIpConnector>>,
    io_timeout: Duration,
    max_framebuffer_bytes: usize,
    info: VncServerInfo,
    framebuffer: VncFrameBuffer,
    last_cut_text: Option<String>,
    cut_text_events: u64,
    bell_count: u64,
    cursor: Option<VncCursor>,
    cursor_events: u64,
    zrle_decompressor: Decompress,
    closed: bool,
}

impl fmt::Debug for VncSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VncSession")
            .field("info", &self.info)
            .field("closed", &self.closed)
            .field("bell_count", &self.bell_count)
            .finish_non_exhaustive()
    }
}

impl VncSession {
    pub async fn connect(config: VncConfig, cancel: CancellationToken) -> Result<Self, VncError> {
        let target = config.target()?;
        config.validate_transport_options()?;
        let stream = tokio::select! {
            _ = cancel.cancelled() => return Err(VncError::Cancelled),
            result = tokio::time::timeout(
                config.connect_timeout,
                TcpStream::connect((target.host(), target.port())),
            ) => match result {
                Ok(Ok(stream)) => stream,
                Ok(Err(error)) => return Err(VncError::Io(error)),
                Err(_) => return Err(VncError::Timeout),
            }
        };
        stream.set_nodelay(true)?;
        Self::connect_stream(Box::new(stream), None, &config, cancel).await
    }

    pub async fn connect_via(
        connector: Arc<dyn DirectTcpIpConnector>,
        target: TcpTarget,
        config: VncConfig,
        cancel: CancellationToken,
    ) -> Result<Self, VncError> {
        config.validate_transport_options()?;
        let stream =
            match Self::open_tunnel_stream(&connector, &target, &config, cancel.clone()).await {
                Ok(stream) => stream,
                Err(error) => {
                    let _ = connector.close().await;
                    return Err(error);
                }
            };
        Self::connect_stream(stream, Some(connector), &config, cancel).await
    }

    pub async fn connect_via_config(
        connector: Arc<dyn DirectTcpIpConnector>,
        config: VncConfig,
        cancel: CancellationToken,
    ) -> Result<Self, VncError> {
        let target = config.target()?;
        Self::connect_via(connector, target, config, cancel).await
    }

    pub(crate) async fn open_tunnel_stream(
        connector: &Arc<dyn DirectTcpIpConnector>,
        target: &TcpTarget,
        config: &VncConfig,
        cancel: CancellationToken,
    ) -> Result<Box<dyn TunnelStream>, VncError> {
        let open = connector.open_tcpip(target, cancel.child_token());
        tokio::select! {
            _ = cancel.cancelled() => Err(VncError::Cancelled),
            result = tokio::time::timeout(config.connect_timeout, open) => match result {
                Ok(Ok(stream)) => Ok(stream),
                Ok(Err(TransportError::Cancelled)) => Err(VncError::Cancelled),
                Ok(Err(error)) => Err(error.into()),
                Err(_) => Err(VncError::Timeout),
            },
        }
    }

    pub(crate) async fn connect_tunnel_stream(
        stream: Box<dyn TunnelStream>,
        config: &VncConfig,
        cancel: CancellationToken,
    ) -> Result<Self, VncError> {
        Self::connect_stream(stream, None, config, cancel).await
    }

    async fn connect_stream(
        stream: Box<dyn TunnelStream>,
        connector: Option<Arc<dyn DirectTcpIpConnector>>,
        config: &VncConfig,
        cancel: CancellationToken,
    ) -> Result<Self, VncError> {
        let mut session = Self {
            stream,
            connector,
            io_timeout: config.io_timeout,
            max_framebuffer_bytes: config.max_framebuffer_bytes,
            info: VncServerInfo {
                width: 0,
                height: 0,
                name: String::new(),
                pixel_format: VncPixelFormat::rgbx8888_little_endian(),
                negotiated_version: (3, RFB_MAX_MINOR),
            },
            framebuffer: VncFrameBuffer {
                width: 0,
                height: 0,
                rgba: Vec::new(),
            },
            last_cut_text: None,
            cut_text_events: 0,
            bell_count: 0,
            cursor: None,
            cursor_events: 0,
            zrle_decompressor: Decompress::new(true),
            closed: false,
        };
        if let Err(error) = session.handshake(&cancel, config.password.as_ref()).await {
            let _ = session.close().await;
            return Err(error);
        }
        Ok(session)
    }

    pub fn server_info(&self) -> &VncServerInfo {
        &self.info
    }

    pub fn framebuffer(&self) -> &VncFrameBuffer {
        &self.framebuffer
    }

    pub fn last_cut_text(&self) -> Option<&str> {
        self.last_cut_text.as_deref()
    }

    pub const fn cut_text_events(&self) -> u64 {
        self.cut_text_events
    }

    pub const fn bell_count(&self) -> u64 {
        self.bell_count
    }

    pub const fn cursor_events(&self) -> u64 {
        self.cursor_events
    }

    pub fn cursor(&self) -> Option<&VncCursor> {
        self.cursor.as_ref()
    }

    pub async fn request_update(
        &mut self,
        incremental: bool,
        cancel: CancellationToken,
    ) -> Result<(), VncError> {
        if self.closed {
            return Err(VncError::Closed);
        }
        let mut message = [0_u8; 10];
        message[0] = 3;
        message[1] = u8::from(incremental);
        message[6..8].copy_from_slice(&self.info.width.to_be_bytes());
        message[8..10].copy_from_slice(&self.info.height.to_be_bytes());
        self.write_all(&message, &cancel).await
    }

    pub async fn read_update(
        &mut self,
        cancel: CancellationToken,
    ) -> Result<VncUpdateStats, VncError> {
        if self.closed {
            return Err(VncError::Closed);
        }
        loop {
            match self.read_u8(&cancel).await? {
                0 => return self.read_framebuffer_update(&cancel).await,
                1 => {
                    let _padding = self.read_u8(&cancel).await?;
                    let first = usize::from(self.read_u16(&cancel).await?);
                    let count = usize::from(self.read_u16(&cancel).await?);
                    if first.saturating_add(count) > 256 {
                        return Err(VncError::Protocol(
                            "colour map range exceeds 256 entries".to_owned(),
                        ));
                    }
                    let length = count * 6;
                    let mut payload = vec![0_u8; length];
                    self.read_exact(&mut payload, &cancel).await?;
                }
                2 => self.bell_count = self.bell_count.saturating_add(1),
                SERVER_CUT_TEXT_MESSAGE => {
                    let _padding = self.read_exact_array::<3>(&cancel).await?;
                    let length = self.read_u32(&cancel).await?;
                    let length =
                        usize::try_from(length).map_err(|_| VncError::ClipboardTooLarge)?;
                    if length > MAX_VNC_CUT_TEXT_BYTES {
                        return Err(VncError::ClipboardTooLarge);
                    }
                    let mut payload = vec![0_u8; length];
                    self.read_exact(&mut payload, &cancel).await?;
                    self.last_cut_text = Some(decode_server_cut_text(&payload));
                    self.cut_text_events = self.cut_text_events.saturating_add(1);
                }
                other => {
                    return Err(VncError::Protocol(format!(
                        "unknown server message type {other}"
                    )));
                }
            }
        }
    }

    pub async fn send_pointer(
        &mut self,
        x: u16,
        y: u16,
        button_mask: u8,
        cancel: CancellationToken,
    ) -> Result<(), VncError> {
        if self.closed {
            return Err(VncError::Closed);
        }
        let x = x.min(self.info.width.saturating_sub(1));
        let y = y.min(self.info.height.saturating_sub(1));
        let mut message = [0_u8; 6];
        message[0] = 5;
        message[1] = button_mask;
        message[2..4].copy_from_slice(&x.to_be_bytes());
        message[4..6].copy_from_slice(&y.to_be_bytes());
        self.write_all(&message, &cancel).await
    }

    pub async fn send_key(
        &mut self,
        keysym: u32,
        down: bool,
        cancel: CancellationToken,
    ) -> Result<(), VncError> {
        if self.closed {
            return Err(VncError::Closed);
        }
        let mut message = [0_u8; 8];
        message[0] = 4;
        message[1] = u8::from(down);
        message[4..8].copy_from_slice(&keysym.to_be_bytes());
        self.write_all(&message, &cancel).await
    }

    pub async fn send_client_cut_text(
        &mut self,
        text: &str,
        cancel: CancellationToken,
    ) -> Result<(), VncError> {
        if self.closed {
            return Err(VncError::Closed);
        }
        let text = VncCutText::encode(text)?;
        self.send_cut_text(&text, cancel).await
    }

    pub async fn send_cut_text(
        &mut self,
        text: &VncCutText,
        cancel: CancellationToken,
    ) -> Result<(), VncError> {
        if self.closed {
            return Err(VncError::Closed);
        }
        let length = u32::try_from(text.len()).map_err(|_| VncError::ClipboardTooLarge)?;
        let mut message = [0_u8; 8];
        message[0] = CLIENT_CUT_TEXT_MESSAGE;
        message[4..8].copy_from_slice(&length.to_be_bytes());
        self.write_all(&message, &cancel).await?;
        self.write_all(text.as_bytes(), &cancel).await
    }

    pub async fn close(&mut self) -> Result<(), VncError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let shutdown = self.stream.shutdown().await;
        let connector = self.connector.take();
        let connector_result = match connector {
            Some(connector) => connector.close().await.map_err(VncError::from),
            None => Ok(()),
        };
        match shutdown {
            Ok(()) => connector_result,
            Err(error) => Err(VncError::Io(error)),
        }
    }

    async fn handshake(
        &mut self,
        cancel: &CancellationToken,
        password: Option<&SecretText>,
    ) -> Result<(), VncError> {
        let mut server_version = [0_u8; 12];
        self.read_exact(&mut server_version, cancel).await?;
        let version = std::str::from_utf8(&server_version)
            .map_err(|_| VncError::Protocol("server version is not ASCII".to_owned()))?;
        if !version.starts_with("RFB ") || !version.ends_with('\n') || version.as_bytes()[7] != b'.'
        {
            return Err(VncError::UnsupportedVersion(
                String::from_utf8_lossy(&server_version).trim().to_owned(),
            ));
        }
        let major = version[4..7]
            .parse::<u32>()
            .map_err(|_| VncError::UnsupportedVersion(version.trim().to_owned()))?;
        let minor = version[8..11]
            .parse::<u32>()
            .map_err(|_| VncError::UnsupportedVersion(version.trim().to_owned()))?;
        if major != 3 || minor < RFB_MIN_MINOR {
            return Err(VncError::UnsupportedVersion(version.trim().to_owned()));
        }
        let minor = minor.min(RFB_MAX_MINOR);
        self.write_all(format!("RFB 003.{minor:03}\n").as_bytes(), cancel)
            .await?;

        self.negotiate_security(minor, password, cancel).await?;

        self.write_all(&[1], cancel).await?;
        let width = self.read_u16(cancel).await?;
        let height = self.read_u16(cancel).await?;
        let mut pixel_bytes = [0_u8; 16];
        self.read_exact(&mut pixel_bytes, cancel).await?;
        let server_pixel_format = VncPixelFormat::parse(&pixel_bytes);
        let name_length = self.read_u32(cancel).await?;
        if name_length > MAX_SERVER_NAME_BYTES {
            return Err(VncError::FrameTooLarge);
        }
        let mut name = vec![0_u8; name_length as usize];
        self.read_exact(&mut name, cancel).await?;
        self.framebuffer = VncFrameBuffer::new(width, height, self.max_framebuffer_bytes)?;
        let negotiated_version = (3, minor);
        self.info = VncServerInfo {
            width,
            height,
            name: String::from_utf8_lossy(&name).into_owned(),
            pixel_format: server_pixel_format,
            negotiated_version,
        };

        let forced = VncPixelFormat::rgbx8888_little_endian();
        let mut set_pixel_format = [0_u8; 20];
        set_pixel_format[0] = 0;
        set_pixel_format[4..20].copy_from_slice(&forced.encode());
        self.write_all(&set_pixel_format, cancel).await?;
        self.info.pixel_format = forced;

        let encodings = [
            ENCODING_ZRLE,
            ENCODING_HEXTILE,
            ENCODING_COPY_RECT,
            ENCODING_RAW,
            ENCODING_DESKTOP_SIZE,
            ENCODING_RICH_CURSOR,
        ];
        let mut message = vec![0_u8; 4 + encodings.len() * 4];
        message[0] = 2;
        message[2..4].copy_from_slice(&(encodings.len() as u16).to_be_bytes());
        for (index, encoding) in encodings.into_iter().enumerate() {
            let offset = 4 + index * 4;
            message[offset..offset + 4].copy_from_slice(&encoding.to_be_bytes());
        }
        self.write_all(&message, cancel).await?;
        self.request_update(false, cancel.clone()).await
    }

    async fn negotiate_security(
        &mut self,
        minor: u32,
        password: Option<&SecretText>,
        cancel: &CancellationToken,
    ) -> Result<(), VncError> {
        let selected = if minor == 3 {
            let security = self.read_u32(cancel).await?;
            if security == 0 {
                return Err(VncError::Protocol(
                    "server rejected all security types".to_owned(),
                ));
            }
            u8::try_from(security)
                .map_err(|_| VncError::Protocol("3.3 security type is out of range".to_owned()))?
        } else {
            let count = usize::from(self.read_u8(cancel).await?);
            if count == 0 {
                let reason = self.read_reason(password, cancel).await?;
                return Err(VncError::AuthenticationFailed(reason));
            }
            let mut offered = vec![0_u8; count];
            self.read_exact(&mut offered, cancel).await?;
            let selected = choose_security(&offered, password.is_some()).ok_or_else(|| {
                VncError::AuthenticationFailed("server offered no usable security type".to_owned())
            })?;
            self.write_all(&[selected], cancel).await?;
            selected
        };

        match selected {
            SECURITY_NONE => {
                if minor >= 8 {
                    self.read_security_result(minor, password, cancel).await?;
                }
                Ok(())
            }
            SECURITY_VNC_AUTH => {
                let Some(password) = password else {
                    return Err(VncError::AuthenticationFailed(
                        "VNC password is required by the server".to_owned(),
                    ));
                };
                self.authenticate_vnc(password, cancel).await?;
                self.read_security_result(minor, Some(password), cancel)
                    .await
            }
            other => Err(VncError::UnsupportedSecurity(other)),
        }
    }

    async fn authenticate_vnc(
        &mut self,
        password: &SecretText,
        cancel: &CancellationToken,
    ) -> Result<(), VncError> {
        let challenge = self.read_exact_array::<16>(cancel).await?;
        let mut response = vnc_auth_response(&challenge, password)?;
        let write_result = self.write_all(&response, cancel).await;
        response.zeroize();
        write_result
    }

    async fn read_security_result(
        &mut self,
        minor: u32,
        password: Option<&SecretText>,
        cancel: &CancellationToken,
    ) -> Result<(), VncError> {
        let result = self.read_u32(cancel).await?;
        if result == 0 {
            return Ok(());
        }
        if minor >= 8 {
            let reason = self.read_reason(password, cancel).await?;
            return Err(VncError::AuthenticationFailed(reason));
        }
        Err(VncError::AuthenticationFailed(format!(
            "server rejected authentication (result {result})"
        )))
    }

    async fn read_reason(
        &mut self,
        password: Option<&SecretText>,
        cancel: &CancellationToken,
    ) -> Result<String, VncError> {
        let length = self.read_u32(cancel).await?;
        if length > 16 * 1024 {
            return Err(VncError::FrameTooLarge);
        }
        let mut reason = vec![0_u8; length as usize];
        self.read_exact(&mut reason, cancel).await?;
        Ok(sanitize_auth_reason(
            &String::from_utf8_lossy(&reason),
            password,
        ))
    }

    async fn read_framebuffer_update(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<VncUpdateStats, VncError> {
        let _padding = self.read_u8(cancel).await?;
        let count = usize::from(self.read_u16(cancel).await?);
        let mut stats = VncUpdateStats {
            rectangles: count,
            ..VncUpdateStats::default()
        };
        for _ in 0..count {
            let x = self.read_u16(cancel).await?;
            let y = self.read_u16(cancel).await?;
            let width = self.read_u16(cancel).await?;
            let height = self.read_u16(cancel).await?;
            let encoding = self.read_i32(cancel).await?;
            match encoding {
                ENCODING_RAW => {
                    self.framebuffer.validate_rect(x, y, width, height)?;
                    let length = usize::from(width)
                        .checked_mul(usize::from(height))
                        .and_then(|pixels| pixels.checked_mul(4))
                        .ok_or(VncError::FrameTooLarge)?;
                    if length > self.max_framebuffer_bytes {
                        return Err(VncError::FrameTooLarge);
                    }
                    let mut pixels = vec![0_u8; length];
                    self.read_exact(&mut pixels, cancel).await?;
                    self.framebuffer
                        .write_rgbx_rect(x, y, width, height, &pixels)?;
                    stats.raw_rectangles += 1;
                }
                ENCODING_HEXTILE => {
                    self.framebuffer.validate_rect(x, y, width, height)?;
                    self.read_hextile_rect(x, y, width, height, cancel).await?;
                    stats.hextile_rectangles += 1;
                }
                ENCODING_ZRLE => {
                    self.framebuffer.validate_rect(x, y, width, height)?;
                    self.read_zrle_rect(x, y, width, height, cancel).await?;
                    stats.zrle_rectangles += 1;
                }
                ENCODING_COPY_RECT => {
                    let source_x = self.read_u16(cancel).await?;
                    let source_y = self.read_u16(cancel).await?;
                    self.framebuffer
                        .copy_rect(source_x, source_y, x, y, width, height)?;
                    stats.copied_rectangles += 1;
                }
                ENCODING_DESKTOP_SIZE => {
                    self.framebuffer
                        .resize(width, height, self.max_framebuffer_bytes)?;
                    self.info.width = width;
                    self.info.height = height;
                    stats.resized = true;
                }
                ENCODING_RICH_CURSOR => {
                    self.read_rich_cursor(x, y, width, height, cancel).await?;
                    stats.cursor_rectangles += 1;
                }
                other => return Err(VncError::UnsupportedEncoding(other)),
            }
        }
        Ok(stats)
    }

    async fn read_hextile_rect(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        cancel: &CancellationToken,
    ) -> Result<(), VncError> {
        let mut background = [0_u8; 4];
        let mut foreground = [0_u8; 4];
        for top in (0..height).step_by(HEXTILE_TILE_SIZE) {
            let tile_height = (height - top).min(HEXTILE_TILE_SIZE as u16);
            for left in (0..width).step_by(HEXTILE_TILE_SIZE) {
                let tile_width = (width - left).min(HEXTILE_TILE_SIZE as u16);
                let flags = self.read_u8(cancel).await?;
                if flags & !0x1f != 0 {
                    return Err(VncError::Protocol(format!(
                        "Hextile subencoding has unknown bits: {flags:#x}"
                    )));
                }
                if flags & HEXTILE_RAW != 0 {
                    let length = usize::from(tile_width)
                        .checked_mul(usize::from(tile_height))
                        .and_then(|pixels| pixels.checked_mul(4))
                        .ok_or(VncError::FrameTooLarge)?;
                    let mut pixels = vec![0_u8; length];
                    self.read_exact(&mut pixels, cancel).await?;
                    self.framebuffer.write_rgbx_rect(
                        x + left,
                        y + top,
                        tile_width,
                        tile_height,
                        &pixels,
                    )?;
                    continue;
                }
                if flags & HEXTILE_BACKGROUND != 0 {
                    background = self.read_exact_array::<4>(cancel).await?;
                }
                if flags & HEXTILE_FOREGROUND != 0 {
                    foreground = self.read_exact_array::<4>(cancel).await?;
                }
                self.framebuffer.fill_rgbx_rect(
                    x + left,
                    y + top,
                    tile_width,
                    tile_height,
                    background,
                )?;
                if flags & HEXTILE_SUBRECTS == 0 {
                    continue;
                }
                let count = usize::from(self.read_u8(cancel).await?);
                for _ in 0..count {
                    let colour = if flags & HEXTILE_COLOURED != 0 {
                        self.read_exact_array::<4>(cancel).await?
                    } else {
                        foreground
                    };
                    let position = self.read_exact_array::<2>(cancel).await?;
                    let sub_x = u16::from(position[0] >> 4);
                    let sub_y = u16::from(position[0] & 0x0f);
                    let sub_width = u16::from(position[1] >> 4) + 1;
                    let sub_height = u16::from(position[1] & 0x0f) + 1;
                    if sub_x + sub_width > tile_width || sub_y + sub_height > tile_height {
                        return Err(VncError::Protocol(
                            "Hextile subrectangle is outside its tile".to_owned(),
                        ));
                    }
                    self.framebuffer.fill_rgbx_rect(
                        x + left + sub_x,
                        y + top + sub_y,
                        sub_width,
                        sub_height,
                        colour,
                    )?;
                }
            }
        }
        Ok(())
    }

    async fn read_zrle_rect(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        cancel: &CancellationToken,
    ) -> Result<(), VncError> {
        let pixels = usize::from(width)
            .checked_mul(usize::from(height))
            .ok_or(VncError::FrameTooLarge)?;
        let tile_columns = usize::from(width).div_ceil(ZRLE_TILE_SIZE);
        let tile_rows = usize::from(height).div_ceil(ZRLE_TILE_SIZE);
        let tiles = tile_columns
            .checked_mul(tile_rows)
            .ok_or(VncError::FrameTooLarge)?;
        let decompressed_limit = pixels
            .checked_mul(4)
            .and_then(|value| {
                tiles
                    .checked_mul(128)
                    .and_then(|overhead| value.checked_add(overhead))
            })
            .and_then(|value| value.checked_add(256))
            .ok_or(VncError::FrameTooLarge)?;
        let compressed_limit = decompressed_limit
            .checked_add(decompressed_limit / 16)
            .and_then(|value| value.checked_add(4_096))
            .ok_or(VncError::FrameTooLarge)?;
        let compressed_length_u32 = self.read_u32(cancel).await?;
        let compressed_length =
            usize::try_from(compressed_length_u32).map_err(|_| VncError::FrameTooLarge)?;
        if compressed_length > compressed_limit {
            return Err(VncError::FrameTooLarge);
        }
        let decompressed = self
            .read_zrle_stream(compressed_length, decompressed_limit, cancel)
            .await?;
        decode_zrle_tiles(&mut self.framebuffer, &decompressed, x, y, width, height)
    }

    async fn read_zrle_stream(
        &mut self,
        compressed_length: usize,
        output_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, VncError> {
        let capacity = output_limit.checked_add(1).ok_or(VncError::FrameTooLarge)?;
        let mut output = Vec::with_capacity(capacity);
        let mut remaining = compressed_length;
        let mut chunk = [0_u8; 16 * 1024];
        while remaining > 0 {
            let take = remaining.min(chunk.len());
            self.read_exact(&mut chunk[..take], cancel).await?;
            remaining -= take;
            let mut offset = 0;
            while offset < take {
                let before_in = self.zrle_decompressor.total_in();
                let before_out = output.len();
                let status = self
                    .zrle_decompressor
                    .decompress_vec(&chunk[offset..take], &mut output, FlushDecompress::Sync)
                    .map_err(|error| VncError::Protocol(format!("invalid ZRLE stream: {error}")))?;
                let consumed = self.zrle_decompressor.total_in().saturating_sub(before_in) as usize;
                offset += consumed;
                if output.len() > output_limit {
                    return Err(VncError::FrameTooLarge);
                }
                if status == FlateStatus::StreamEnd && offset < take {
                    return Err(VncError::Protocol(
                        "ZRLE zlib stream ended before rectangle compressed data".to_owned(),
                    ));
                }
                if consumed == 0 && output.len() == before_out {
                    return Err(VncError::Protocol(
                        "ZRLE decompressor made no progress".to_owned(),
                    ));
                }
            }
        }
        loop {
            let before_out = output.len();
            self.zrle_decompressor
                .decompress_vec(&[], &mut output, FlushDecompress::Sync)
                .map_err(|error| VncError::Protocol(format!("invalid ZRLE stream: {error}")))?;
            if output.len() > output_limit {
                return Err(VncError::FrameTooLarge);
            }
            if output.len() == before_out {
                break;
            }
        }
        Ok(output)
    }

    async fn read_rich_cursor(
        &mut self,
        hot_x: u16,
        hot_y: u16,
        width: u16,
        height: u16,
        cancel: &CancellationToken,
    ) -> Result<(), VncError> {
        if width == 0 || height == 0 {
            self.cursor = None;
            self.cursor_events = self.cursor_events.saturating_add(1);
            return Ok(());
        }
        if width > MAX_CURSOR_DIMENSION || height > MAX_CURSOR_DIMENSION {
            return Err(VncError::Protocol(format!(
                "cursor is {width}x{height}, exceeding {MAX_CURSOR_DIMENSION} pixels"
            )));
        }
        let pixels = usize::from(width)
            .checked_mul(usize::from(height))
            .ok_or(VncError::FrameTooLarge)?;
        let pixel_bytes = pixels.checked_mul(4).ok_or(VncError::FrameTooLarge)?;
        let mask_stride = usize::from(width).div_ceil(8);
        let mask_bytes = mask_stride
            .checked_mul(usize::from(height))
            .ok_or(VncError::FrameTooLarge)?;
        let total = pixel_bytes
            .checked_add(mask_bytes)
            .ok_or(VncError::FrameTooLarge)?;
        let mut payload = vec![0_u8; total];
        self.read_exact(&mut payload, cancel).await?;
        let mut rgba = vec![0_u8; pixel_bytes];
        for row in 0..usize::from(height) {
            let mask_row =
                &payload[pixel_bytes + row * mask_stride..pixel_bytes + (row + 1) * mask_stride];
            for column in 0..usize::from(width) {
                let mask = (mask_row[column / 8] >> (7 - (column % 8))) & 1;
                if mask == 0 {
                    continue;
                }
                let pixel = (row * usize::from(width) + column) * 4;
                rgba[pixel] = payload[pixel + 2];
                rgba[pixel + 1] = payload[pixel + 1];
                rgba[pixel + 2] = payload[pixel];
                rgba[pixel + 3] = 255;
            }
        }
        self.cursor = Some(VncCursor {
            hot_x,
            hot_y,
            width,
            height,
            rgba,
        });
        self.cursor_events = self.cursor_events.saturating_add(1);
        Ok(())
    }

    async fn read_exact(
        &mut self,
        buffer: &mut [u8],
        cancel: &CancellationToken,
    ) -> Result<(), VncError> {
        tokio::select! {
            _ = cancel.cancelled() => Err(VncError::Cancelled),
            result = tokio::time::timeout(self.io_timeout, self.stream.read_exact(buffer)) => {
                match result {
                    Ok(Ok(_)) => Ok(()),
                    Ok(Err(error)) => Err(VncError::Io(error)),
                    Err(_) => Err(VncError::Timeout),
                }
            }
        }
    }

    async fn read_exact_array<const N: usize>(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<[u8; N], VncError> {
        let mut buffer = [0_u8; N];
        self.read_exact(&mut buffer, cancel).await?;
        Ok(buffer)
    }

    async fn read_u8(&mut self, cancel: &CancellationToken) -> Result<u8, VncError> {
        Ok(self.read_exact_array::<1>(cancel).await?[0])
    }

    async fn read_u16(&mut self, cancel: &CancellationToken) -> Result<u16, VncError> {
        Ok(u16::from_be_bytes(
            self.read_exact_array::<2>(cancel).await?,
        ))
    }

    async fn read_u32(&mut self, cancel: &CancellationToken) -> Result<u32, VncError> {
        Ok(u32::from_be_bytes(
            self.read_exact_array::<4>(cancel).await?,
        ))
    }

    async fn read_i32(&mut self, cancel: &CancellationToken) -> Result<i32, VncError> {
        Ok(i32::from_be_bytes(
            self.read_exact_array::<4>(cancel).await?,
        ))
    }

    async fn write_all(
        &mut self,
        bytes: &[u8],
        cancel: &CancellationToken,
    ) -> Result<(), VncError> {
        tokio::select! {
            _ = cancel.cancelled() => Err(VncError::Cancelled),
            result = tokio::time::timeout(self.io_timeout, self.stream.write_all(bytes)) => {
                match result {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(error)) => Err(VncError::Io(error)),
                    Err(_) => Err(VncError::Timeout),
                }
            }
        }
    }
}

impl Drop for VncSession {
    fn drop(&mut self) {
        if let Some(connector) = self.connector.take()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                let _ = connector.close().await;
            });
        }
    }
}

struct ZrleReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> ZrleReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn read_u8(&mut self) -> Result<u8, VncError> {
        let value = *self
            .data
            .get(self.position)
            .ok_or_else(|| VncError::Protocol("truncated ZRLE tile data".to_owned()))?;
        self.position += 1;
        Ok(value)
    }

    fn read_bytes(&mut self, length: usize) -> Result<&'a [u8], VncError> {
        let end = self
            .position
            .checked_add(length)
            .ok_or_else(|| VncError::Protocol("ZRLE tile length overflow".to_owned()))?;
        let bytes = self
            .data
            .get(self.position..end)
            .ok_or_else(|| VncError::Protocol("truncated ZRLE tile data".to_owned()))?;
        self.position = end;
        Ok(bytes)
    }

    fn read_pixel(&mut self) -> Result<[u8; 4], VncError> {
        let bytes = self.read_bytes(ZRLE_CPIXEL_BYTES)?;
        Ok([bytes[0], bytes[1], bytes[2], 0])
    }

    fn read_run_length(&mut self, maximum: usize) -> Result<usize, VncError> {
        let mut length = 1_usize;
        loop {
            let value = self.read_u8()?;
            length = length
                .checked_add(usize::from(value))
                .ok_or_else(|| VncError::Protocol("ZRLE run length overflow".to_owned()))?;
            if length > maximum {
                return Err(VncError::Protocol(
                    "ZRLE run exceeds the remaining tile pixels".to_owned(),
                ));
            }
            if value != 255 {
                return Ok(length);
            }
        }
    }
}

fn decode_zrle_tiles(
    framebuffer: &mut VncFrameBuffer,
    data: &[u8],
    x: u16,
    y: u16,
    width: u16,
    height: u16,
) -> Result<(), VncError> {
    let mut reader = ZrleReader::new(data);
    for top in (0..height).step_by(ZRLE_TILE_SIZE) {
        let tile_height = (height - top).min(ZRLE_TILE_SIZE as u16);
        for left in (0..width).step_by(ZRLE_TILE_SIZE) {
            let tile_width = (width - left).min(ZRLE_TILE_SIZE as u16);
            decode_zrle_tile(
                framebuffer,
                &mut reader,
                x + left,
                y + top,
                tile_width,
                tile_height,
            )?;
        }
    }
    if reader.position != data.len() {
        return Err(VncError::Protocol(
            "ZRLE decompressed stream has trailing bytes".to_owned(),
        ));
    }
    Ok(())
}

fn decode_zrle_tile(
    framebuffer: &mut VncFrameBuffer,
    reader: &mut ZrleReader<'_>,
    x: u16,
    y: u16,
    width: u16,
    height: u16,
) -> Result<(), VncError> {
    let pixels = usize::from(width)
        .checked_mul(usize::from(height))
        .ok_or(VncError::FrameTooLarge)?;
    let mut tile = vec![0_u8; pixels * 4];
    let mode = reader.read_u8()?;
    let palette_size = usize::from(mode & 0x7f);
    let rle = mode & 0x80 != 0;
    match mode {
        0 => {
            for pixel in tile.as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(&reader.read_pixel()?);
            }
        }
        1 => {
            let colour = reader.read_pixel()?;
            fill_zrle_tile(&mut tile, 0, pixels, colour);
        }
        _ if !rle && (2..=16).contains(&palette_size) => {
            let palette = read_zrle_palette(reader, palette_size)?;
            let bits = match palette_size {
                2 => 1,
                3..=4 => 2,
                _ => 4,
            };
            let row_bytes = (usize::from(width) * bits).div_ceil(8);
            for row in 0..usize::from(height) {
                let packed = reader.read_bytes(row_bytes)?;
                for column in 0..usize::from(width) {
                    let bit_offset = column * bits;
                    let shift = 8 - bits - (bit_offset % 8);
                    let choice = usize::from((packed[bit_offset / 8] >> shift) & ((1 << bits) - 1));
                    let colour = *palette.get(choice).ok_or_else(|| {
                        VncError::Protocol("ZRLE palette index is out of range".to_owned())
                    })?;
                    write_zrle_tile_pixel(&mut tile, row * usize::from(width) + column, colour);
                }
            }
        }
        _ if rle && palette_size == 0 => {
            let mut position = 0;
            while position < pixels {
                let colour = reader.read_pixel()?;
                let run = reader.read_run_length(pixels - position)?;
                fill_zrle_tile(&mut tile, position, run, colour);
                position += run;
            }
        }
        _ if rle && palette_size >= 2 => {
            let palette = read_zrle_palette(reader, palette_size)?;
            let mut position = 0;
            while position < pixels {
                let choice = reader.read_u8()?;
                let index = usize::from(choice & 0x7f);
                let run = if choice & 0x80 != 0 {
                    reader.read_run_length(pixels - position)?
                } else {
                    1
                };
                let colour = *palette.get(index).ok_or_else(|| {
                    VncError::Protocol("ZRLE palette index is out of range".to_owned())
                })?;
                fill_zrle_tile(&mut tile, position, run, colour);
                position += run;
            }
        }
        _ => {
            return Err(VncError::Protocol(format!(
                "invalid ZRLE tile subencoding {mode}"
            )));
        }
    }
    framebuffer.write_rgbx_rect(x, y, width, height, &tile)
}

fn read_zrle_palette(reader: &mut ZrleReader<'_>, size: usize) -> Result<Vec<[u8; 4]>, VncError> {
    let mut palette = Vec::with_capacity(size);
    for _ in 0..size {
        palette.push(reader.read_pixel()?);
    }
    Ok(palette)
}

fn write_zrle_tile_pixel(tile: &mut [u8], position: usize, colour: [u8; 4]) {
    let offset = position * 4;
    tile[offset..offset + 4].copy_from_slice(&colour);
}

fn fill_zrle_tile(tile: &mut [u8], start: usize, count: usize, colour: [u8; 4]) {
    for position in start..start + count {
        write_zrle_tile_pixel(tile, position, colour);
    }
}

fn decode_server_cut_text(payload: &[u8]) -> String {
    payload.iter().map(|byte| char::from(*byte)).collect()
}

fn choose_security(offered: &[u8], has_password: bool) -> Option<u8> {
    if offered.is_empty() {
        return None;
    }
    if has_password && offered.contains(&SECURITY_VNC_AUTH) {
        return Some(SECURITY_VNC_AUTH);
    }
    if offered.contains(&SECURITY_NONE) {
        return Some(SECURITY_NONE);
    }
    if offered.contains(&SECURITY_VNC_AUTH) {
        return Some(SECURITY_VNC_AUTH);
    }
    offered
        .iter()
        .copied()
        .find(|security| *security != SECURITY_INVALID)
}

fn vnc_auth_response(challenge: &[u8; 16], password: &SecretText) -> Result<[u8; 16], VncError> {
    let password_bytes = password.expose().as_bytes();
    if password_bytes.is_empty() {
        return Err(VncError::InvalidConfig(
            "VNC password must not be empty".to_owned(),
        ));
    }
    let mut key = [0_u8; 8];
    let copied = password_bytes.len().min(key.len());
    key[..copied].copy_from_slice(&password_bytes[..copied]);
    for byte in &mut key {
        *byte = byte.reverse_bits();
    }
    let response = (|| {
        weak_key_test(&key).map_err(|_| {
            VncError::InvalidConfig(
                "VNC password produces a weak DES key; choose another password".to_owned(),
            )
        })?;
        let cipher = Des::new_from_slice(&key).map_err(|_| {
            VncError::InvalidConfig("VNC password could not initialize DES".to_owned())
        })?;
        let mut first = Block::<Des>::try_from(&challenge[..8]).map_err(|_| {
            VncError::InvalidConfig("VNC challenge block has an invalid length".to_owned())
        })?;
        let mut second = Block::<Des>::try_from(&challenge[8..]).map_err(|_| {
            VncError::InvalidConfig("VNC challenge block has an invalid length".to_owned())
        })?;
        cipher.encrypt_block(&mut first);
        cipher.encrypt_block(&mut second);
        let mut response = [0_u8; 16];
        response[..8].copy_from_slice(&first);
        response[8..].copy_from_slice(&second);
        Ok(response)
    })();
    key.zeroize();
    response
}

fn sanitize_auth_reason(reason: &str, password: Option<&SecretText>) -> String {
    let mut sanitized = reason.replace('\0', " ");
    if let Some(password) = password {
        let secret = password.expose();
        if !secret.is_empty() {
            sanitized = sanitized.replace(secret, "[REDACTED]");
            let truncated = &secret.as_bytes()[..secret.len().min(8)];
            if truncated.len() != secret.len()
                && let Ok(truncated) = std::str::from_utf8(truncated)
            {
                sanitized = sanitized.replace(truncated, "[REDACTED]");
            }
        }
    }
    let normalized = sanitized
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let limited = normalized
        .chars()
        .take(MAX_AUTH_REASON_CHARS)
        .collect::<String>();
    if limited.is_empty() {
        "server rejected authentication".to_owned()
    } else {
        limited
    }
}

pub fn keysym_for_char(character: char) -> Option<u32> {
    let value = u32::from(character);
    ((0x20..=0x7e).contains(&value) || (0xa0..=0xff).contains(&value)).then_some(value)
}

pub fn keysym_for_key(name: &str) -> Option<u32> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "enter" | "return" => 0xff0d,
        "escape" | "esc" => 0xff1b,
        "insert" => 0xff63,
        "delete" => 0xffff,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "end" => 0xff57,
        "f1" => 0xffbe,
        "f2" => 0xffbf,
        "f3" => 0xffc0,
        "f4" => 0xffc1,
        "f5" => 0xffc2,
        "f6" => 0xffc3,
        "f7" => 0xffc4,
        "f8" => 0xffc5,
        "f9" => 0xffc6,
        "f10" => 0xffc7,
        "f11" => 0xffc8,
        "f12" => 0xffc9,
        "shift" => 0xffe1,
        "control" | "ctrl" => 0xffe3,
        "meta" | "alt" => 0xffe9,
        "super" | "cmd" | "command" => 0xffeb,
        "capslock" => 0xffe5,
        "space" => 0x20,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    const RFB_VERSION: &str = "RFB 003.008\n";
    const AUTH_CHALLENGE: [u8; 16] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f,
    ];
    const AUTH_RESPONSE: [u8; 16] = [
        0xb8, 0x66, 0x92, 0x41, 0x25, 0xc8, 0xee, 0xbb, 0x9d, 0xeb, 0xc1, 0xdb, 0x61, 0xc5, 0x38,
        0xe2,
    ];

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use async_trait::async_trait;
    use flate2::{Compress, Compression, FlushCompress};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex as AsyncMutex;

    use super::*;

    fn server_rect(
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        encoding: i32,
        payload: &[u8],
        output: &mut Vec<u8>,
    ) {
        output.extend_from_slice(&x.to_be_bytes());
        output.extend_from_slice(&y.to_be_bytes());
        output.extend_from_slice(&width.to_be_bytes());
        output.extend_from_slice(&height.to_be_bytes());
        output.extend_from_slice(&encoding.to_be_bytes());
        output.extend_from_slice(payload);
    }

    fn bgrx(red: u8, green: u8, blue: u8) -> [u8; 4] {
        [blue, green, red, 0]
    }

    fn rgba(red: u8, green: u8, blue: u8) -> [u8; 4] {
        [red, green, blue, 255]
    }

    fn zrle_cpixel(red: u8, green: u8, blue: u8) -> [u8; 3] {
        [blue, green, red]
    }

    fn rgba_at(framebuffer: &VncFrameBuffer, x: u16, y: u16) -> [u8; 4] {
        let offset = (usize::from(y) * usize::from(framebuffer.width()) + usize::from(x)) * 4;
        framebuffer.rgba()[offset..offset + 4]
            .try_into()
            .expect("rgba pixel")
    }

    fn rle_length_bytes(count: usize) -> Vec<u8> {
        assert!(count > 0);
        let mut remaining = count - 1;
        let mut bytes = Vec::new();
        while remaining >= 255 {
            bytes.push(255);
            remaining -= 255;
        }
        bytes.push(remaining as u8);
        bytes
    }

    struct MockZrleCompressor(Compress);

    impl MockZrleCompressor {
        fn new() -> Self {
            Self(Compress::new(Compression::default(), true))
        }

        fn rect_payload(&mut self, decompressed: &[u8]) -> Vec<u8> {
            let mut compressed = Vec::new();
            let mut offset = 0;
            let mut buffer = [0_u8; 16 * 1024];
            loop {
                let before_in = self.0.total_in();
                let before_out = self.0.total_out();
                let _status = self
                    .0
                    .compress(&decompressed[offset..], &mut buffer, FlushCompress::Sync)
                    .expect("compress ZRLE payload");
                let consumed = (self.0.total_in() - before_in) as usize;
                let produced = (self.0.total_out() - before_out) as usize;
                offset += consumed;
                compressed.extend_from_slice(&buffer[..produced]);
                if offset == decompressed.len() && produced < buffer.len() {
                    break;
                }
                assert!(
                    consumed > 0 || produced > 0,
                    "ZRLE compressor made no progress"
                );
            }
            let mut payload = Vec::with_capacity(4 + compressed.len());
            payload.extend_from_slice(&(compressed.len() as u32).to_be_bytes());
            payload.extend_from_slice(&compressed);
            payload
        }
    }

    struct MockVncConnector {
        expected_target: TcpTarget,
        stream: AsyncMutex<Option<Box<dyn TunnelStream>>>,
        open_calls: AtomicUsize,
        close_calls: AtomicUsize,
        closed: AtomicBool,
        wait_for_cancel: bool,
        fail_open: bool,
    }

    impl MockVncConnector {
        fn with_stream(target: TcpTarget, stream: impl TunnelStream + 'static) -> Arc<Self> {
            Arc::new(Self {
                expected_target: target,
                stream: AsyncMutex::new(Some(Box::new(stream))),
                open_calls: AtomicUsize::new(0),
                close_calls: AtomicUsize::new(0),
                closed: AtomicBool::new(false),
                wait_for_cancel: false,
                fail_open: false,
            })
        }

        fn pending(target: TcpTarget, fail_open: bool) -> Arc<Self> {
            Arc::new(Self {
                expected_target: target,
                stream: AsyncMutex::new(None),
                open_calls: AtomicUsize::new(0),
                close_calls: AtomicUsize::new(0),
                closed: AtomicBool::new(false),
                wait_for_cancel: !fail_open,
                fail_open,
            })
        }

        fn open_calls(&self) -> usize {
            self.open_calls.load(Ordering::SeqCst)
        }

        fn close_calls(&self) -> usize {
            self.close_calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl DirectTcpIpConnector for MockVncConnector {
        async fn open_tcpip(
            &self,
            target: &TcpTarget,
            cancel: CancellationToken,
        ) -> Result<Box<dyn TunnelStream>, TransportError> {
            assert_eq!(target, &self.expected_target);
            self.open_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail_open {
                return Err(TransportError::ChannelOpenFailed(
                    "mock direct-tcpip failure".to_owned(),
                ));
            }
            if self.wait_for_cancel {
                cancel.cancelled().await;
                return Err(TransportError::Cancelled);
            }
            self.stream
                .lock()
                .await
                .take()
                .ok_or(TransportError::Closed)
        }

        async fn is_closed(&self) -> bool {
            self.closed.load(Ordering::SeqCst)
        }

        async fn close(&self) -> Result<(), TransportError> {
            self.close_calls.fetch_add(1, Ordering::SeqCst);
            self.closed.store(true, Ordering::SeqCst);
            self.stream.lock().await.take();
            Ok(())
        }
    }

    async fn spawn_mock_server(
        width: u16,
        height: u16,
        update: Vec<u8>,
        security: Vec<u8>,
    ) -> (VncConfig, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            stream
                .write_all(RFB_VERSION.as_bytes())
                .await
                .expect("version");
            let mut client_version = [0_u8; 12];
            stream
                .read_exact(&mut client_version)
                .await
                .expect("client version");
            assert_eq!(&client_version, RFB_VERSION.as_bytes());
            stream.write_all(&security).await.expect("security");
            let mut selected = [0_u8; 1];
            stream.read_exact(&mut selected).await.expect("select");
            assert_eq!(selected[0], SECURITY_NONE);
            stream
                .write_all(&0_u32.to_be_bytes())
                .await
                .expect("result");
            let mut shared = [0_u8; 1];
            stream.read_exact(&mut shared).await.expect("shared");
            let mut init = Vec::new();
            init.extend_from_slice(&width.to_be_bytes());
            init.extend_from_slice(&height.to_be_bytes());
            init.extend_from_slice(
                &VncPixelFormat {
                    bits_per_pixel: 16,
                    depth: 15,
                    big_endian: false,
                    true_colour: true,
                    red_max: 31,
                    green_max: 31,
                    blue_max: 31,
                    red_shift: 10,
                    green_shift: 5,
                    blue_shift: 0,
                }
                .encode(),
            );
            init.extend_from_slice(&8_u32.to_be_bytes());
            init.extend_from_slice(b"mock-vnc");
            stream.write_all(&init).await.expect("server init");
            let mut client_settings = vec![0_u8; 20 + 28 + 10];
            stream
                .read_exact(&mut client_settings)
                .await
                .expect("client settings");
            stream.write_all(&update).await.expect("update");
            client_settings
        });
        (VncConfig::new("127.0.0.1", port), task)
    }

    async fn read_update_error(width: u16, height: u16, update: Vec<u8>) -> VncError {
        let (config, server) =
            spawn_mock_server(width, height, update, vec![1, SECURITY_NONE]).await;
        let cancel = CancellationToken::new();
        let mut session = VncSession::connect(config, cancel.clone())
            .await
            .expect("connect");
        let error = session
            .read_update(cancel)
            .await
            .expect_err("update should fail");
        let _ = session.close().await;
        server.await.expect("server");
        error
    }

    async fn write_server_init<S>(stream: &mut S, width: u16, height: u16, name: &str)
    where
        S: tokio::io::AsyncWrite + Unpin,
    {
        let mut init = Vec::new();
        init.extend_from_slice(&width.to_be_bytes());
        init.extend_from_slice(&height.to_be_bytes());
        init.extend_from_slice(&VncPixelFormat::rgbx8888_little_endian().encode());
        init.extend_from_slice(&(name.len() as u32).to_be_bytes());
        init.extend_from_slice(name.as_bytes());
        stream.write_all(&init).await.expect("server init");
    }

    async fn read_auth_response<S>(stream: &mut S) -> [u8; 16]
    where
        S: tokio::io::AsyncRead + Unpin,
    {
        let mut response = [0_u8; 16];
        stream
            .read_exact(&mut response)
            .await
            .expect("auth response");
        response
    }

    async fn spawn_vnc_auth_success(minor: u32) -> (VncConfig, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let task = tokio::spawn(async move {
            let version = format!("RFB 003.{minor:03}\n");
            let (mut stream, _) = listener.accept().await.expect("accept");
            stream.write_all(version.as_bytes()).await.expect("version");
            let mut client_version = [0_u8; 12];
            stream
                .read_exact(&mut client_version)
                .await
                .expect("client version");
            assert_eq!(&client_version, version.as_bytes());
            if minor == 3 {
                stream
                    .write_all(&u32::from(SECURITY_VNC_AUTH).to_be_bytes())
                    .await
                    .expect("security type");
            } else {
                stream
                    .write_all(&[2, SECURITY_NONE, SECURITY_VNC_AUTH])
                    .await
                    .expect("security list");
                let mut selected = [0_u8; 1];
                stream.read_exact(&mut selected).await.expect("select");
                assert_eq!(selected[0], SECURITY_VNC_AUTH);
            }
            stream.write_all(&AUTH_CHALLENGE).await.expect("challenge");
            let response = read_auth_response(&mut stream).await;
            assert_eq!(response, AUTH_RESPONSE);
            stream
                .write_all(&0_u32.to_be_bytes())
                .await
                .expect("security result");
            let mut shared = [0_u8; 1];
            stream.read_exact(&mut shared).await.expect("shared");
            write_server_init(&mut stream, 1, 1, "vnc-auth").await;
            let mut settings = vec![0_u8; 20 + 28 + 10];
            stream
                .read_exact(&mut settings)
                .await
                .expect("client settings");
            response.to_vec()
        });
        (
            VncConfig::new("127.0.0.1", port).with_password("password"),
            task,
        )
    }

    async fn spawn_vnc_auth_failure(
        minor: u32,
        client_password: &'static str,
        expected_response: [u8; 16],
        expected_request: [u8; 16],
        reason: Option<&'static str>,
    ) -> (VncConfig, tokio::task::JoinHandle<[u8; 16]>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let task = tokio::spawn(async move {
            let version = format!("RFB 003.{minor:03}\n");
            let (mut stream, _) = listener.accept().await.expect("accept");
            stream.write_all(version.as_bytes()).await.expect("version");
            let mut client_version = [0_u8; 12];
            stream
                .read_exact(&mut client_version)
                .await
                .expect("client version");
            assert_eq!(&client_version, version.as_bytes());
            if minor == 3 {
                stream
                    .write_all(&u32::from(SECURITY_VNC_AUTH).to_be_bytes())
                    .await
                    .expect("security type");
            } else {
                stream
                    .write_all(&[1, SECURITY_VNC_AUTH])
                    .await
                    .expect("security list");
                let mut selected = [0_u8; 1];
                stream.read_exact(&mut selected).await.expect("select");
                assert_eq!(selected[0], SECURITY_VNC_AUTH);
            }
            stream.write_all(&AUTH_CHALLENGE).await.expect("challenge");
            let response = read_auth_response(&mut stream).await;
            assert_eq!(response, expected_request);
            assert_ne!(response, expected_response);
            stream
                .write_all(&1_u32.to_be_bytes())
                .await
                .expect("security result");
            if let Some(reason) = reason {
                stream
                    .write_all(&(reason.len() as u32).to_be_bytes())
                    .await
                    .expect("reason length");
                stream.write_all(reason.as_bytes()).await.expect("reason");
            }
            response
        });
        (
            VncConfig::new("127.0.0.1", port).with_password(client_password),
            task,
        )
    }

    #[tokio::test]
    async fn handshake_raw_and_copy_rect_update() {
        let mut update = vec![0, 0, 0, 2];
        server_rect(
            0,
            0,
            2,
            1,
            ENCODING_RAW,
            &[0, 0, 255, 0, 0, 255, 0, 0],
            &mut update,
        );
        server_rect(1, 0, 1, 1, ENCODING_COPY_RECT, &[0, 0, 0, 0], &mut update);
        let (config, server) =
            spawn_mock_server(2, 1, update, vec![2, SECURITY_NONE, SECURITY_VNC_AUTH]).await;
        let cancel = CancellationToken::new();
        let mut session = VncSession::connect(config, cancel.clone())
            .await
            .expect("connect");
        assert_eq!(session.server_info().name, "mock-vnc");
        assert_eq!(session.server_info().negotiated_version, (3, 8));
        let stats = session.read_update(cancel.clone()).await.expect("update");
        assert_eq!(stats.rectangles, 2);
        assert_eq!(stats.raw_rectangles, 1);
        assert_eq!(stats.copied_rectangles, 1);
        assert_eq!(
            session.framebuffer().rgba(),
            &[255, 0, 0, 255, 255, 0, 0, 255]
        );
        session.close().await.expect("close");
        let settings = server.await.expect("server");
        assert_eq!(settings[0], 0);
        assert_eq!(settings[1..4], [0, 0, 0]);
        assert_eq!(settings[4], 32);
        assert_eq!(settings[20], 2);
        assert_eq!(settings[22..24], [0, 6]);
    }

    #[tokio::test]
    async fn decodes_hextile_raw_solid_colored_and_inherited_tiles() {
        let background = bgrx(10, 20, 30);
        let foreground = bgrx(40, 50, 60);
        let accent = bgrx(70, 80, 90);
        let mut payload = vec![HEXTILE_RAW];
        for row in 0..HEXTILE_TILE_SIZE {
            for column in 0..HEXTILE_TILE_SIZE {
                payload.extend_from_slice(&bgrx((row * HEXTILE_TILE_SIZE + column) as u8, 40, 80));
            }
        }

        payload.push(HEXTILE_BACKGROUND | HEXTILE_FOREGROUND | HEXTILE_SUBRECTS | HEXTILE_COLOURED);
        payload.extend_from_slice(&background);
        payload.extend_from_slice(&foreground);
        payload.push(1);
        payload.extend_from_slice(&accent);
        payload.extend_from_slice(&[0x23, 0x31]);

        payload.push(HEXTILE_SUBRECTS);
        payload.push(1);
        payload.extend_from_slice(&[0x12, 0x24]);

        payload.push(0);

        let mut update = vec![0, 0, 0, 1];
        server_rect(0, 0, 32, 32, ENCODING_HEXTILE, &payload, &mut update);
        let (config, server) = spawn_mock_server(32, 32, update, vec![1, SECURITY_NONE]).await;
        let cancel = CancellationToken::new();
        let mut session = VncSession::connect(config, cancel.clone())
            .await
            .expect("connect");
        let stats = session.read_update(cancel.clone()).await.expect("hextile");

        assert_eq!(stats.rectangles, 1);
        assert_eq!(stats.hextile_rectangles, 1);
        let framebuffer = session.framebuffer();
        assert_eq!(rgba_at(framebuffer, 0, 0), [0, 40, 80, 255]);
        assert_eq!(rgba_at(framebuffer, 15, 15), [255, 40, 80, 255]);
        assert_eq!(rgba_at(framebuffer, 16, 0), [10, 20, 30, 255]);
        assert_eq!(rgba_at(framebuffer, 17, 3), [10, 20, 30, 255]);
        assert_eq!(rgba_at(framebuffer, 18, 3), [70, 80, 90, 255]);
        assert_eq!(rgba_at(framebuffer, 21, 4), [70, 80, 90, 255]);
        assert_eq!(rgba_at(framebuffer, 22, 4), [10, 20, 30, 255]);
        assert_eq!(rgba_at(framebuffer, 0, 16), [10, 20, 30, 255]);
        assert_eq!(rgba_at(framebuffer, 1, 18), [40, 50, 60, 255]);
        assert_eq!(rgba_at(framebuffer, 3, 22), [40, 50, 60, 255]);
        assert_eq!(rgba_at(framebuffer, 4, 22), [10, 20, 30, 255]);
        assert_eq!(rgba_at(framebuffer, 31, 31), [10, 20, 30, 255]);

        session.close().await.expect("close");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn decodes_mixed_raw_hextile_zrle_copy_rect_and_cursor_update() {
        let mut compressor = MockZrleCompressor::new();
        let mut solid_tile = vec![1];
        solid_tile.extend_from_slice(&zrle_cpixel(255, 0, 255));
        let zrle_payload = compressor.rect_payload(&solid_tile);

        let mut update = vec![0, 0, 0, 5];
        server_rect(
            0,
            0,
            2,
            1,
            ENCODING_RAW,
            &[0, 0, 255, 0, 0, 255, 0, 0],
            &mut update,
        );
        server_rect(2, 0, 2, 1, ENCODING_COPY_RECT, &[0, 0, 0, 0], &mut update);
        server_rect(
            0,
            1,
            1,
            1,
            ENCODING_HEXTILE,
            &[HEXTILE_BACKGROUND, 255, 0, 0, 0],
            &mut update,
        );
        server_rect(1, 1, 1, 1, ENCODING_ZRLE, &zrle_payload, &mut update);
        server_rect(
            1,
            0,
            2,
            1,
            ENCODING_RICH_CURSOR,
            &[0, 0, 255, 0, 0, 255, 0, 0, 0x80],
            &mut update,
        );

        let (config, server) = spawn_mock_server(4, 2, update, vec![1, SECURITY_NONE]).await;
        let cancel = CancellationToken::new();
        let mut session = VncSession::connect(config, cancel.clone())
            .await
            .expect("connect");
        let stats = session
            .read_update(cancel.clone())
            .await
            .expect("mixed update");

        assert_eq!(stats.rectangles, 5);
        assert_eq!(stats.raw_rectangles, 1);
        assert_eq!(stats.copied_rectangles, 1);
        assert_eq!(stats.hextile_rectangles, 1);
        assert_eq!(stats.zrle_rectangles, 1);
        assert_eq!(stats.cursor_rectangles, 1);
        let framebuffer = session.framebuffer();
        assert_eq!(rgba_at(framebuffer, 0, 0), [255, 0, 0, 255]);
        assert_eq!(rgba_at(framebuffer, 1, 0), [0, 255, 0, 255]);
        assert_eq!(rgba_at(framebuffer, 2, 0), [255, 0, 0, 255]);
        assert_eq!(rgba_at(framebuffer, 3, 0), [0, 255, 0, 255]);
        assert_eq!(rgba_at(framebuffer, 0, 1), [0, 0, 255, 255]);
        assert_eq!(rgba_at(framebuffer, 1, 1), [255, 0, 255, 255]);
        let cursor = session.cursor().expect("cursor");
        assert_eq!((cursor.hot_x, cursor.hot_y), (1, 0));
        assert_eq!((cursor.width, cursor.height), (2, 1));
        assert_eq!(cursor.rgba(), &[255, 0, 0, 255, 0, 0, 0, 0]);
        assert_eq!(session.cursor_events(), 1);

        session.close().await.expect("close");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn decodes_all_zrle_modes_across_tiles_and_continues_zlib_stream() {
        let mut compressor = MockZrleCompressor::new();
        let mut update = vec![0, 0, 0, 8];

        let solid = rgba(10, 20, 30);
        let mut solid_tile = vec![1];
        solid_tile.extend_from_slice(&zrle_cpixel(10, 20, 30));
        let solid_payload = compressor.rect_payload(&solid_tile);
        server_rect(0, 0, 64, 64, ENCODING_ZRLE, &solid_payload, &mut update);

        let raw_colours = [rgba(255, 0, 0), rgba(0, 255, 0), rgba(0, 0, 255)];
        let mut raw_tile = vec![0];
        for colour in raw_colours {
            raw_tile.extend_from_slice(&zrle_cpixel(colour[0], colour[1], colour[2]));
        }
        let raw_payload = compressor.rect_payload(&raw_tile);
        server_rect(64, 0, 3, 1, ENCODING_ZRLE, &raw_payload, &mut update);

        let palette_two = [rgba(5, 6, 7), rgba(200, 100, 50)];
        let mut packed_two = vec![2];
        for colour in palette_two {
            packed_two.extend_from_slice(&zrle_cpixel(colour[0], colour[1], colour[2]));
        }
        packed_two.push(0xa0);
        let packed_two_payload = compressor.rect_payload(&packed_two);
        server_rect(67, 0, 3, 1, ENCODING_ZRLE, &packed_two_payload, &mut update);

        let palette_three = [rgba(11, 12, 13), rgba(21, 22, 23), rgba(31, 32, 33)];
        let mut packed_three = vec![3];
        for colour in palette_three {
            packed_three.extend_from_slice(&zrle_cpixel(colour[0], colour[1], colour[2]));
        }
        packed_three.push(0x84);
        let packed_three_payload = compressor.rect_payload(&packed_three);
        server_rect(
            70,
            0,
            3,
            1,
            ENCODING_ZRLE,
            &packed_three_payload,
            &mut update,
        );

        let mut packed_sixteen = vec![16];
        let mut palette_sixteen = Vec::new();
        for index in 0..16_u8 {
            let colour = rgba(index * 10, 200 - index * 5, index);
            palette_sixteen.push(colour);
            packed_sixteen.extend_from_slice(&zrle_cpixel(colour[0], colour[1], colour[2]));
        }
        packed_sixteen.extend_from_slice(&[0xf7, 0x10]);
        let packed_sixteen_payload = compressor.rect_payload(&packed_sixteen);
        server_rect(
            73,
            0,
            3,
            1,
            ENCODING_ZRLE,
            &packed_sixteen_payload,
            &mut update,
        );

        let mut raw_wide = Vec::new();
        for tile in 0..2 {
            raw_wide.push(0);
            for column in 0..64 {
                let index = (tile * 64 + column) as u8;
                raw_wide.extend_from_slice(&zrle_cpixel(index * 2, index, 200));
            }
        }
        let raw_wide_payload = compressor.rect_payload(&raw_wide);
        server_rect(0, 20, 128, 1, ENCODING_ZRLE, &raw_wide_payload, &mut update);

        let mut plain_rle = vec![0x80];
        plain_rle.extend_from_slice(&zrle_cpixel(17, 34, 51));
        plain_rle.extend_from_slice(&rle_length_bytes(300));
        plain_rle.extend_from_slice(&zrle_cpixel(68, 85, 102));
        plain_rle.extend_from_slice(&rle_length_bytes(20));
        let plain_rle_payload = compressor.rect_payload(&plain_rle);
        server_rect(64, 1, 64, 5, ENCODING_ZRLE, &plain_rle_payload, &mut update);

        let mut palette_rle = vec![0x82];
        palette_rle.extend_from_slice(&zrle_cpixel(1, 2, 3));
        palette_rle.extend_from_slice(&zrle_cpixel(4, 5, 6));
        palette_rle.extend_from_slice(&[0x80, 1, 0x01, 0x81, 1]);
        let palette_rle_payload = compressor.rect_payload(&palette_rle);
        server_rect(
            64,
            6,
            5,
            1,
            ENCODING_ZRLE,
            &palette_rle_payload,
            &mut update,
        );

        let mut second_update = vec![0, 0, 0, 1];
        let mut continued_tile = vec![1];
        continued_tile.extend_from_slice(&zrle_cpixel(25, 50, 75));
        let continued_payload = compressor.rect_payload(&continued_tile);
        server_rect(
            120,
            30,
            1,
            1,
            ENCODING_ZRLE,
            &continued_payload,
            &mut second_update,
        );
        update.extend_from_slice(&second_update);

        let (config, server) = spawn_mock_server(128, 64, update, vec![1, SECURITY_NONE]).await;
        let cancel = CancellationToken::new();
        let mut session = VncSession::connect(config, cancel.clone())
            .await
            .expect("connect");
        let stats = session
            .read_update(cancel.clone())
            .await
            .expect("first zrle update");

        assert_eq!(stats.rectangles, 8);
        assert_eq!(stats.zrle_rectangles, 8);
        let framebuffer = session.framebuffer();
        assert_eq!(rgba_at(framebuffer, 0, 0), solid);
        assert_eq!(rgba_at(framebuffer, 63, 63), solid);
        assert_eq!(rgba_at(framebuffer, 64, 0), raw_colours[0]);
        assert_eq!(rgba_at(framebuffer, 65, 0), raw_colours[1]);
        assert_eq!(rgba_at(framebuffer, 66, 0), raw_colours[2]);
        assert_eq!(rgba_at(framebuffer, 67, 0), palette_two[1]);
        assert_eq!(rgba_at(framebuffer, 68, 0), palette_two[0]);
        assert_eq!(rgba_at(framebuffer, 69, 0), palette_two[1]);
        assert_eq!(rgba_at(framebuffer, 70, 0), palette_three[2]);
        assert_eq!(rgba_at(framebuffer, 71, 0), palette_three[0]);
        assert_eq!(rgba_at(framebuffer, 72, 0), palette_three[1]);
        assert_eq!(rgba_at(framebuffer, 73, 0), palette_sixteen[15]);
        assert_eq!(rgba_at(framebuffer, 74, 0), palette_sixteen[7]);
        assert_eq!(rgba_at(framebuffer, 75, 0), palette_sixteen[1]);
        assert_eq!(rgba_at(framebuffer, 0, 20), [0, 0, 200, 255]);
        assert_eq!(rgba_at(framebuffer, 63, 20), [126, 63, 200, 255]);
        assert_eq!(rgba_at(framebuffer, 64, 20), [128, 64, 200, 255]);
        assert_eq!(rgba_at(framebuffer, 127, 20), [254, 127, 200, 255]);
        assert_eq!(rgba_at(framebuffer, 64, 1), [17, 34, 51, 255]);
        assert_eq!(rgba_at(framebuffer, 107, 5), [17, 34, 51, 255]);
        assert_eq!(rgba_at(framebuffer, 108, 5), [68, 85, 102, 255]);
        assert_eq!(rgba_at(framebuffer, 127, 5), [68, 85, 102, 255]);
        assert_eq!(rgba_at(framebuffer, 64, 6), [1, 2, 3, 255]);
        assert_eq!(rgba_at(framebuffer, 65, 6), [1, 2, 3, 255]);
        assert_eq!(rgba_at(framebuffer, 66, 6), [4, 5, 6, 255]);
        assert_eq!(rgba_at(framebuffer, 67, 6), [4, 5, 6, 255]);
        assert_eq!(rgba_at(framebuffer, 68, 6), [4, 5, 6, 255]);

        let second_stats = session
            .read_update(cancel.clone())
            .await
            .expect("continued zrle update");
        assert_eq!(second_stats.rectangles, 1);
        assert_eq!(second_stats.zrle_rectangles, 1);
        assert_eq!(rgba_at(session.framebuffer(), 120, 30), [25, 50, 75, 255]);

        session.close().await.expect("close");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn rich_cursor_uses_mask_hotspot_and_can_be_cleared() {
        const WIDTH: usize = 9;
        const HEIGHT: usize = 2;
        let mut cursor_update = vec![0, 0, 0, 1];
        let mut payload = Vec::new();
        for index in 0..WIDTH * HEIGHT {
            payload.extend_from_slice(&bgrx(
                (index * 7) as u8,
                (index * 11) as u8,
                (index * 13) as u8,
            ));
        }
        payload.extend_from_slice(&[0x81, 0x80, 0x40, 0x80]);
        server_rect(
            8,
            1,
            WIDTH as u16,
            HEIGHT as u16,
            ENCODING_RICH_CURSOR,
            &payload,
            &mut cursor_update,
        );
        let mut clear_update = vec![0, 0, 0, 1];
        server_rect(0, 0, 0, 0, ENCODING_RICH_CURSOR, &[], &mut clear_update);
        cursor_update.extend_from_slice(&clear_update);

        let (config, server) = spawn_mock_server(
            WIDTH as u16,
            HEIGHT as u16,
            cursor_update,
            vec![1, SECURITY_NONE],
        )
        .await;
        let cancel = CancellationToken::new();
        let mut session = VncSession::connect(config, cancel.clone())
            .await
            .expect("connect");
        let stats = session
            .read_update(cancel.clone())
            .await
            .expect("cursor update");

        assert_eq!(stats.rectangles, 1);
        assert_eq!(stats.cursor_rectangles, 1);
        let cursor = session.cursor().expect("cursor");
        assert_eq!((cursor.hot_x, cursor.hot_y), (8, 1));
        assert_eq!((cursor.width, cursor.height), (WIDTH as u16, HEIGHT as u16));
        assert_eq!(cursor.rgba().len(), WIDTH * HEIGHT * 4);
        for (x, y, expected) in [
            (0, 0, [0, 0, 0, 255]),
            (1, 0, [0, 0, 0, 0]),
            (7, 0, [49, 77, 91, 255]),
            (8, 0, [56, 88, 104, 255]),
            (1, 1, [70, 110, 130, 255]),
            (7, 1, [0, 0, 0, 0]),
            (8, 1, [119, 187, 221, 255]),
        ] {
            let offset = (y * WIDTH + x) * 4;
            assert_eq!(&cursor.rgba()[offset..offset + 4], expected);
        }
        assert_eq!(session.cursor_events(), 1);

        let clear_stats = session
            .read_update(cancel.clone())
            .await
            .expect("cursor clear");
        assert_eq!(clear_stats.cursor_rectangles, 1);
        assert!(session.cursor().is_none());
        assert_eq!(session.cursor_events(), 2);

        session.close().await.expect("close");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn rejects_malicious_and_malformed_encoded_updates() {
        let mut oversized = vec![0, 0, 0, 1];
        server_rect(
            0,
            0,
            1,
            1,
            ENCODING_ZRLE,
            &u32::MAX.to_be_bytes(),
            &mut oversized,
        );
        let error = read_update_error(1, 1, oversized).await;
        assert!(matches!(error, VncError::FrameTooLarge), "{error:?}");

        let mut oversized_compressor = MockZrleCompressor::new();
        let bomb_payload = oversized_compressor.rect_payload(&vec![0_u8; 1_024]);
        let mut bomb = vec![0, 0, 0, 1];
        server_rect(0, 0, 1, 1, ENCODING_ZRLE, &bomb_payload, &mut bomb);
        let error = read_update_error(1, 1, bomb).await;
        assert!(matches!(error, VncError::FrameTooLarge), "{error:?}");

        let mut invalid_stream = vec![0, 0, 0, 1];
        let mut invalid_payload = 8_u32.to_be_bytes().to_vec();
        invalid_payload.extend_from_slice(&[0xff; 8]);
        server_rect(
            0,
            0,
            1,
            1,
            ENCODING_ZRLE,
            &invalid_payload,
            &mut invalid_stream,
        );
        let error = read_update_error(1, 1, invalid_stream).await;
        assert!(matches!(error, VncError::Protocol(_)), "{error:?}");

        let mut truncated_compressor = MockZrleCompressor::new();
        let truncated_payload = truncated_compressor.rect_payload(&[0]);
        let mut truncated = vec![0, 0, 0, 1];
        server_rect(
            0,
            0,
            1,
            1,
            ENCODING_ZRLE,
            &truncated_payload,
            &mut truncated,
        );
        let error = read_update_error(1, 1, truncated).await;
        assert!(matches!(error, VncError::Protocol(_)), "{error:?}");

        let mut trailing_compressor = MockZrleCompressor::new();
        let trailing_payload = trailing_compressor.rect_payload(&[1, 0, 0, 0, 0xff]);
        let mut trailing = vec![0, 0, 0, 1];
        server_rect(0, 0, 1, 1, ENCODING_ZRLE, &trailing_payload, &mut trailing);
        let error = read_update_error(1, 1, trailing).await;
        assert!(matches!(error, VncError::Protocol(_)), "{error:?}");

        let mut invalid_hextile = vec![0, 0, 0, 1];
        server_rect(0, 0, 1, 1, ENCODING_HEXTILE, &[0x20], &mut invalid_hextile);
        let error = read_update_error(1, 1, invalid_hextile).await;
        assert!(matches!(error, VncError::Protocol(_)), "{error:?}");

        let mut invalid_subrect = vec![0, 0, 0, 1];
        server_rect(
            0,
            0,
            2,
            2,
            ENCODING_HEXTILE,
            &[
                HEXTILE_BACKGROUND | HEXTILE_SUBRECTS,
                0,
                0,
                0,
                0,
                1,
                0x11,
                0x10,
            ],
            &mut invalid_subrect,
        );
        let error = read_update_error(2, 2, invalid_subrect).await;
        assert!(matches!(error, VncError::Protocol(_)), "{error:?}");
    }

    #[tokio::test]
    async fn server_cut_text_decodes_iso_8859_1_and_enforces_payload_limit() {
        let clipboard = b"caf\xe9 \xff";
        let mut update = vec![SERVER_CUT_TEXT_MESSAGE, 0, 0, 0];
        update.extend_from_slice(&(clipboard.len() as u32).to_be_bytes());
        update.extend_from_slice(clipboard);
        let mut framebuffer_update = vec![0, 0, 0, 1];
        server_rect(
            0,
            0,
            1,
            1,
            ENCODING_RAW,
            &[0, 0, 0, 0],
            &mut framebuffer_update,
        );
        update.extend_from_slice(&framebuffer_update);
        let (config, server) = spawn_mock_server(1, 1, update, vec![1, SECURITY_NONE]).await;
        let cancel = CancellationToken::new();
        let mut session = VncSession::connect(config, cancel.clone())
            .await
            .expect("connect");
        let update_result = session.read_update(cancel.clone()).await;
        let _settings = server.await.expect("server");
        let stats = update_result.expect("cut text update");
        assert_eq!(stats.rectangles, 1);
        assert_eq!(session.last_cut_text(), Some("café ÿ"));
        assert_eq!(session.cut_text_events(), 1);
        session.close().await.expect("close");

        let mut oversized = vec![SERVER_CUT_TEXT_MESSAGE, 0, 0, 0];
        oversized.extend_from_slice(&((MAX_VNC_CUT_TEXT_BYTES + 1) as u32).to_be_bytes());
        let error = read_update_error(1, 1, oversized).await;
        assert!(matches!(error, VncError::ClipboardTooLarge), "{error:?}");

        let mut truncated = vec![SERVER_CUT_TEXT_MESSAGE, 0, 0, 0];
        truncated.extend_from_slice(&4_u32.to_be_bytes());
        truncated.extend_from_slice(b"ab");
        let error = read_update_error(1, 1, truncated).await;
        assert!(
            matches!(error, VncError::Io(ref io) if io.kind() == std::io::ErrorKind::UnexpectedEof),
            "{error:?}"
        );

        let mut maximum = vec![SERVER_CUT_TEXT_MESSAGE, 0, 0, 0];
        maximum.extend_from_slice(&(MAX_VNC_CUT_TEXT_BYTES as u32).to_be_bytes());
        maximum.resize(8 + MAX_VNC_CUT_TEXT_BYTES, b'A');
        maximum.extend_from_slice(&framebuffer_update);
        let (config, server) = spawn_mock_server(1, 1, maximum, vec![1, SECURITY_NONE]).await;
        let cancel = CancellationToken::new();
        let mut session = VncSession::connect(config, cancel.clone())
            .await
            .expect("connect");
        let update_result = session.read_update(cancel.clone()).await;
        let _settings = server.await.expect("server");
        update_result.expect("maximum cut text");
        let text = session.last_cut_text().expect("cut text");
        assert_eq!(text.len(), MAX_VNC_CUT_TEXT_BYTES);
        assert!(text.bytes().all(|byte| byte == b'A'));
        session.close().await.expect("close");
    }

    #[test]
    fn client_cut_text_encoding_uses_iso_8859_1_redacts_debug_and_enforces_limit() {
        let encoded = VncCutText::encode("\0\t\n\rAéÿ").expect("latin1 cut text");
        assert_eq!(encoded.len(), 7);
        assert_eq!(encoded.as_bytes(), &[0, 9, 10, 13, 65, 0xe9, 0xff]);
        let debug = format!("{encoded:?}");
        assert_eq!(debug, "VncCutText([REDACTED])");
        assert!(!debug.contains("café"));

        assert!(VncCutText::encode("").expect("empty").is_empty());
        for invalid in ["€", "✓", "秘密", "😀"] {
            let error = VncCutText::encode(invalid).expect_err("unsupported cut text");
            assert!(
                matches!(error, VncError::UnsupportedClipboardEncoding),
                "{error:?}"
            );
            assert!(!error.to_string().contains(invalid), "{error}");
        }

        let maximum = "a".repeat(MAX_VNC_CUT_TEXT_BYTES);
        let encoded = VncCutText::encode(&maximum).expect("maximum cut text");
        assert_eq!(encoded.len(), MAX_VNC_CUT_TEXT_BYTES);
        let oversized = "a".repeat(MAX_VNC_CUT_TEXT_BYTES + 1);
        let error = VncCutText::encode(&oversized).expect_err("oversized cut text");
        assert!(matches!(error, VncError::ClipboardTooLarge), "{error:?}");
        assert!(!error.to_string().contains("aaaa"), "{error}");
    }

    #[tokio::test]
    async fn client_cut_text_writes_latin1_message_and_rejects_before_writing() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            stream
                .write_all(RFB_VERSION.as_bytes())
                .await
                .expect("version");
            let mut client_version = [0_u8; 12];
            stream
                .read_exact(&mut client_version)
                .await
                .expect("client version");
            assert_eq!(&client_version, RFB_VERSION.as_bytes());
            stream
                .write_all(&[1, SECURITY_NONE])
                .await
                .expect("security");
            let mut selected = [0_u8; 1];
            stream.read_exact(&mut selected).await.expect("select");
            assert_eq!(selected[0], SECURITY_NONE);
            stream
                .write_all(&0_u32.to_be_bytes())
                .await
                .expect("security result");
            let mut shared = [0_u8; 1];
            stream.read_exact(&mut shared).await.expect("shared");
            write_server_init(&mut stream, 1, 1, "cut-text").await;
            let mut settings = vec![0_u8; 20 + 28 + 10];
            stream
                .read_exact(&mut settings)
                .await
                .expect("client settings");

            let mut header = [0_u8; 8];
            stream
                .read_exact(&mut header)
                .await
                .expect("cut text header");
            assert_eq!(header, [CLIENT_CUT_TEXT_MESSAGE, 0, 0, 0, 0, 0, 0, 5]);
            let mut payload = [0_u8; 5];
            stream
                .read_exact(&mut payload)
                .await
                .expect("cut text payload");
            payload
        });
        let mut session =
            VncSession::connect(VncConfig::new("127.0.0.1", port), CancellationToken::new())
                .await
                .expect("connect");

        let invalid = "private-✓";
        let error = session
            .send_client_cut_text(invalid, CancellationToken::new())
            .await
            .expect_err("unsupported cut text");
        assert!(matches!(error, VncError::UnsupportedClipboardEncoding));
        assert!(!error.to_string().contains("private"));
        let oversized = "x".repeat(MAX_VNC_CUT_TEXT_BYTES + 1);
        let error = session
            .send_client_cut_text(&oversized, CancellationToken::new())
            .await
            .expect_err("oversized cut text");
        assert!(matches!(error, VncError::ClipboardTooLarge));

        session
            .send_client_cut_text("café\n", CancellationToken::new())
            .await
            .expect("send cut text");
        let payload = server.await.expect("server");
        assert_eq!(&payload, b"caf\xe9\n");

        session.close().await.expect("close");
        let error = session
            .send_client_cut_text("closed", CancellationToken::new())
            .await
            .expect_err("closed session");
        assert!(matches!(error, VncError::Closed));
    }

    #[tokio::test]
    async fn handshake_vnc_auth_succeeds_for_33_37_and_38() {
        for minor in [3, 7, 8] {
            let (config, server) = spawn_vnc_auth_success(minor).await;
            let cancel = CancellationToken::new();
            let mut session = VncSession::connect(config, cancel.clone())
                .await
                .expect("authenticated connect");
            assert_eq!(session.server_info().name, "vnc-auth");
            assert_eq!(session.server_info().negotiated_version, (3, minor));
            session.close().await.expect("close");
            let response = server.await.expect("server");
            assert_eq!(response.as_slice(), AUTH_RESPONSE);
        }
    }

    #[tokio::test]
    async fn vnc_auth_failure_handles_version_results_and_redacts_password() {
        let wrong = SecretText::new("wrong");
        let wrong_response = vnc_auth_response(&AUTH_CHALLENGE, &wrong).expect("response");
        for minor in [3, 7] {
            let (config, server) =
                spawn_vnc_auth_failure(minor, "wrong", AUTH_RESPONSE, wrong_response, None).await;
            let error = VncSession::connect(config, CancellationToken::new())
                .await
                .expect_err("authentication failure");
            match error {
                VncError::AuthenticationFailed(reason) => {
                    assert!(reason.contains("result 1"), "{reason}");
                    assert!(!reason.contains("wrong"), "{reason}");
                }
                other => panic!("unexpected error: {other}"),
            }
            server.await.expect("server");
        }

        let reason = "login failed for wrong and wrong-extra\u{1b}[31m";
        let (config, server) =
            spawn_vnc_auth_failure(8, "wrong", AUTH_RESPONSE, wrong_response, Some(reason)).await;
        let error = VncSession::connect(config, CancellationToken::new())
            .await
            .expect_err("authentication failure");
        let VncError::AuthenticationFailed(reason) = error else {
            panic!("unexpected error: {error}");
        };
        assert!(reason.contains("[REDACTED]"), "{reason}");
        assert!(!reason.contains("wrong"), "{reason}");
        assert!(!reason.contains('\u{1b}'), "{reason}");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn vnc_auth_reports_missing_password_without_sending_challenge_response() {
        for minor in [3, 8] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
            let port = listener.local_addr().expect("addr").port();
            let server = tokio::spawn(async move {
                let version = format!("RFB 003.{minor:03}\n");
                let (mut stream, _) = listener.accept().await.expect("accept");
                stream.write_all(version.as_bytes()).await.expect("version");
                let mut client_version = [0_u8; 12];
                stream
                    .read_exact(&mut client_version)
                    .await
                    .expect("client version");
                assert_eq!(&client_version, version.as_bytes());
                if minor == 3 {
                    stream
                        .write_all(&u32::from(SECURITY_VNC_AUTH).to_be_bytes())
                        .await
                        .expect("security type");
                } else {
                    stream
                        .write_all(&[1, SECURITY_VNC_AUTH])
                        .await
                        .expect("security list");
                    let mut selected = [0_u8; 1];
                    stream.read_exact(&mut selected).await.expect("select");
                    assert_eq!(selected[0], SECURITY_VNC_AUTH);
                    let mut response = [0_u8; 16];
                    assert!(
                        stream.read_exact(&mut response).await.is_err(),
                        "client must close without answering challenge"
                    );
                }
            });
            let error =
                VncSession::connect(VncConfig::new("127.0.0.1", port), CancellationToken::new())
                    .await
                    .expect_err("missing password");
            match error {
                VncError::AuthenticationFailed(reason) => {
                    assert!(reason.contains("password"), "{reason}");
                    assert!(reason.contains("required"), "{reason}");
                }
                other => panic!("unexpected error: {other}"),
            }
            server.await.expect("server");
        }
    }

    #[test]
    fn vnc_auth_matches_rfb_des_vector_and_protects_credentials() {
        let password = SecretText::new("password");
        assert_eq!(
            vnc_auth_response(&AUTH_CHALLENGE, &password).expect("response"),
            AUTH_RESPONSE
        );
        let longer = SecretText::new("password-and-more");
        assert_eq!(
            vnc_auth_response(&AUTH_CHALLENGE, &longer).expect("response"),
            AUTH_RESPONSE
        );

        let config = VncConfig::new("vnc.example", 5900).with_password("very-secret-password");
        let debug = format!("{config:?}");
        assert!(debug.contains("[REDACTED]"), "{debug}");
        assert!(!debug.contains("very-secret-password"), "{debug}");

        let weak = SecretText::new("\u{7f}".repeat(8));
        let error = vnc_auth_response(&AUTH_CHALLENGE, &weak).expect_err("weak key");
        assert!(matches!(error, VncError::InvalidConfig(_)));
        assert!(!error.to_string().contains('\u{7f}'), "{error}");
        let empty = SecretText::new("");
        assert!(matches!(
            vnc_auth_response(&AUTH_CHALLENGE, &empty),
            Err(VncError::InvalidConfig(_))
        ));
    }

    #[tokio::test]
    async fn handshake_desktop_size_update_resizes_framebuffer() {
        let mut update = vec![0, 0, 0, 1];
        server_rect(0, 0, 3, 2, ENCODING_DESKTOP_SIZE, &[], &mut update);
        let (config, server) = spawn_mock_server(2, 1, update, vec![1, SECURITY_NONE]).await;
        let cancel = CancellationToken::new();
        let mut session = VncSession::connect(config, cancel.clone())
            .await
            .expect("connect");
        let stats = session.read_update(cancel.clone()).await.expect("resize");
        assert!(stats.resized);
        assert_eq!(stats.rectangles, 1);
        assert_eq!(session.server_info().width, 3);
        assert_eq!(session.server_info().height, 2);
        assert_eq!(session.framebuffer().width(), 3);
        assert_eq!(session.framebuffer().height(), 2);
        assert_eq!(session.framebuffer().rgba(), vec![0; 3 * 2 * 4]);
        session.close().await.expect("close");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn connect_handshake_honors_cancellation() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.expect("accept");
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let task = tokio::spawn(async move {
            VncSession::connect(VncConfig::new("127.0.0.1", port), task_cancel)
                .await
                .map(|_| ())
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("cancellation timeout")
            .expect("join");
        assert!(matches!(result, Err(VncError::Cancelled)));
        server.abort();
    }

    #[test]
    fn targets_accept_only_valid_ipv4_ipv6_and_domains() {
        let ipv4 = VncConfig::new(" 192.0.2.10 ", 5900)
            .target()
            .expect("ipv4 target");
        assert_eq!(ipv4.host(), "192.0.2.10");
        assert_eq!(ipv4.authority(), "192.0.2.10:5900");

        let ipv6 = VncConfig::new("[2001:db8::1]", 5901)
            .target()
            .expect("ipv6 target");
        assert_eq!(ipv6.host(), "2001:db8::1");
        assert_eq!(ipv6.authority(), "[2001:db8::1]:5901");

        let domain = VncConfig::new("VNC.Internal", 5902)
            .target()
            .expect("domain target");
        assert_eq!(domain.host(), "vnc.internal");
        assert_eq!(domain.authority(), "vnc.internal:5902");

        for (host, port) in [
            ("", 5900),
            ("host name", 5900),
            ("host/evil", 5900),
            ("user@host", 5900),
            ("a..b", 5900),
            ("[2001:db8::1", 5900),
            ("host", 0),
        ] {
            assert!(
                VncConfig::new(host, port).target().is_err(),
                "target should be rejected: {host:?}:{port}"
            );
        }
    }

    #[tokio::test]
    async fn connect_via_routes_auth_and_updates_over_direct_tcpip() {
        let target = TcpTarget::new("vnc.internal", 5900).expect("target");
        let (client_stream, mut server_stream) = tokio::io::duplex(64 * 1024);
        let connector = MockVncConnector::with_stream(target.clone(), client_stream);
        let server = tokio::spawn(async move {
            server_stream
                .write_all(RFB_VERSION.as_bytes())
                .await
                .expect("version");
            let mut client_version = [0_u8; 12];
            server_stream
                .read_exact(&mut client_version)
                .await
                .expect("client version");
            assert_eq!(&client_version, RFB_VERSION.as_bytes());
            server_stream
                .write_all(&[2, SECURITY_NONE, SECURITY_VNC_AUTH])
                .await
                .expect("security list");
            let mut selected = [0_u8; 1];
            server_stream
                .read_exact(&mut selected)
                .await
                .expect("select");
            assert_eq!(selected[0], SECURITY_VNC_AUTH);
            server_stream
                .write_all(&AUTH_CHALLENGE)
                .await
                .expect("challenge");
            let response = read_auth_response(&mut server_stream).await;
            assert_eq!(response, AUTH_RESPONSE);
            server_stream
                .write_all(&0_u32.to_be_bytes())
                .await
                .expect("security result");
            let mut shared = [0_u8; 1];
            server_stream.read_exact(&mut shared).await.expect("shared");
            write_server_init(&mut server_stream, 2, 1, "via-vnc").await;
            let mut settings = vec![0_u8; 20 + 28 + 10];
            server_stream
                .read_exact(&mut settings)
                .await
                .expect("client settings");
            let mut update = vec![0, 0, 0, 2];
            server_rect(
                0,
                0,
                2,
                1,
                ENCODING_RAW,
                &[0, 0, 255, 0, 0, 255, 0, 0],
                &mut update,
            );
            server_rect(1, 0, 1, 1, ENCODING_COPY_RECT, &[0, 0, 0, 0], &mut update);
            server_stream.write_all(&update).await.expect("update");
        });
        let config = VncConfig::new("vnc.internal", 5900).with_password("password");
        let mut session = VncSession::connect_via_config(
            Arc::clone(&connector) as Arc<dyn DirectTcpIpConnector>,
            config,
            CancellationToken::new(),
        )
        .await
        .expect("connect via direct-tcpip");
        assert_eq!(connector.open_calls(), 1);
        assert_eq!(session.server_info().name, "via-vnc");
        assert_eq!(session.server_info().negotiated_version, (3, 8));
        let stats = session
            .read_update(CancellationToken::new())
            .await
            .expect("update");
        assert_eq!(stats.rectangles, 2);
        assert_eq!(stats.raw_rectangles, 1);
        assert_eq!(stats.copied_rectangles, 1);
        assert_eq!(
            session.framebuffer().rgba(),
            &[255, 0, 0, 255, 255, 0, 0, 255]
        );
        session.close().await.expect("close");
        assert_eq!(connector.close_calls(), 1);
        assert!(connector.is_closed().await);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn connect_via_cleans_up_open_failures_timeouts_cancellation_and_handshake_errors() {
        let target = TcpTarget::new("vnc.internal", 5900).expect("target");

        let failing = MockVncConnector::pending(target.clone(), true);
        let error = VncSession::connect_via(
            Arc::clone(&failing) as Arc<dyn DirectTcpIpConnector>,
            target.clone(),
            VncConfig::new("vnc.internal", 5900),
            CancellationToken::new(),
        )
        .await
        .expect_err("open failure");
        assert!(matches!(
            error,
            VncError::Tunnel(TransportError::ChannelOpenFailed(_))
        ));
        assert_eq!(failing.open_calls(), 1);
        assert_eq!(failing.close_calls(), 1);

        let pending = MockVncConnector::pending(target.clone(), false);
        let mut timeout_config = VncConfig::new("vnc.internal", 5900);
        timeout_config.connect_timeout = Duration::from_millis(30);
        let error = VncSession::connect_via(
            Arc::clone(&pending) as Arc<dyn DirectTcpIpConnector>,
            target.clone(),
            timeout_config,
            CancellationToken::new(),
        )
        .await
        .expect_err("open timeout");
        assert!(matches!(error, VncError::Timeout));
        assert_eq!(pending.open_calls(), 1);
        assert_eq!(pending.close_calls(), 1);

        let pending = MockVncConnector::pending(target.clone(), false);
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let task_pending = Arc::clone(&pending) as Arc<dyn DirectTcpIpConnector>;
        let task_target = target.clone();
        let task = tokio::spawn(async move {
            VncSession::connect_via(
                task_pending,
                task_target,
                VncConfig::new("vnc.internal", 5900),
                task_cancel,
            )
            .await
            .map(|_| ())
        });
        for _ in 0..100 {
            if pending.open_calls() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(pending.open_calls(), 1);
        cancel.cancel();
        let error = task.await.expect("join").expect_err("cancelled");
        assert!(matches!(error, VncError::Cancelled));
        assert_eq!(pending.close_calls(), 1);

        let (client_stream, server_stream) = tokio::io::duplex(1024);
        let connector = MockVncConnector::with_stream(target.clone(), client_stream);
        let _server = tokio::spawn(async move {
            let mut server_stream = server_stream;
            server_stream
                .write_all(b"RFB 009.999\n")
                .await
                .expect("bad version");
        });
        let error = VncSession::connect_via(
            Arc::clone(&connector) as Arc<dyn DirectTcpIpConnector>,
            target.clone(),
            VncConfig::new("vnc.internal", 5900),
            CancellationToken::new(),
        )
        .await
        .expect_err("handshake error");
        assert!(matches!(error, VncError::UnsupportedVersion(_)));
        assert_eq!(connector.close_calls(), 1);
        assert!(connector.is_closed().await);

        let (client_stream, server_stream) = tokio::io::duplex(1024);
        let connector = MockVncConnector::with_stream(target.clone(), client_stream);
        let server = tokio::spawn(async move {
            let _server_stream = server_stream;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let mut config = VncConfig::new("vnc.internal", 5900);
        config.io_timeout = Duration::from_millis(30);
        let error = VncSession::connect_via(
            Arc::clone(&connector) as Arc<dyn DirectTcpIpConnector>,
            target,
            config,
            CancellationToken::new(),
        )
        .await
        .expect_err("handshake timeout");
        assert!(matches!(error, VncError::Timeout));
        assert_eq!(connector.close_calls(), 1);
        assert!(connector.is_closed().await);
        server.abort();
    }

    #[tokio::test]
    async fn rejects_unsupported_security_and_oversized_server_name() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            stream
                .write_all(RFB_VERSION.as_bytes())
                .await
                .expect("version");
            let mut client_version = [0_u8; 12];
            stream
                .read_exact(&mut client_version)
                .await
                .expect("client version");
            stream.write_all(&[1, 3]).await.expect("security");
            let mut selected = [0_u8; 1];
            stream.read_exact(&mut selected).await.expect("select");
            assert_eq!(selected[0], 3);
        });
        let error =
            VncSession::connect(VncConfig::new("127.0.0.1", port), CancellationToken::new())
                .await
                .expect_err("unsupported security");
        assert!(matches!(error, VncError::UnsupportedSecurity(3)));
        server.await.expect("server");

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            stream
                .write_all(RFB_VERSION.as_bytes())
                .await
                .expect("version");
            let mut client_version = [0_u8; 12];
            stream
                .read_exact(&mut client_version)
                .await
                .expect("client version");
            stream
                .write_all(&[1, SECURITY_NONE])
                .await
                .expect("security");
            let mut selected = [0_u8; 1];
            stream.read_exact(&mut selected).await.expect("select");
            stream
                .write_all(&0_u32.to_be_bytes())
                .await
                .expect("result");
            let mut shared = [0_u8; 1];
            stream.read_exact(&mut shared).await.expect("shared");
            let mut init = vec![0_u8; 20];
            init[1] = 1;
            init[3] = 1;
            init.extend_from_slice(&(MAX_SERVER_NAME_BYTES + 1).to_be_bytes());
            stream.write_all(&init).await.expect("init");
        });
        let error =
            VncSession::connect(VncConfig::new("127.0.0.1", port), CancellationToken::new())
                .await
                .expect_err("oversized name");
        assert!(matches!(error, VncError::FrameTooLarge));
        server.await.expect("server");
    }

    #[test]
    fn framebuffer_rejects_out_of_bounds_and_preserves_copy_overlap() {
        let mut framebuffer = VncFrameBuffer::new(3, 1, 1024).expect("framebuffer");
        framebuffer
            .write_rgbx_rect(0, 0, 3, 1, &[0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0])
            .expect("raw");
        framebuffer.copy_rect(0, 0, 1, 0, 2, 1).expect("copy");
        assert_eq!(
            framebuffer.rgba(),
            &[1, 0, 0, 255, 1, 0, 0, 255, 2, 0, 0, 255]
        );
        assert!(matches!(
            framebuffer.write_rgbx_rect(2, 0, 2, 1, &[0; 8]),
            Err(VncError::Protocol(_))
        ));
    }

    #[test]
    fn zrle_decoder_rejects_invalid_tiles_indices_runs_and_trailing_data() {
        let pixel_zero = zrle_cpixel(1, 2, 3);
        let pixel_one = zrle_cpixel(4, 5, 6);
        let pixel_two = zrle_cpixel(7, 8, 9);
        let mut palette_two = vec![0x02];
        palette_two.extend_from_slice(&pixel_zero);
        palette_two.extend_from_slice(&pixel_one);
        let mut palette_three = vec![0x03];
        palette_three.extend_from_slice(&pixel_zero);
        palette_three.extend_from_slice(&pixel_one);
        palette_three.extend_from_slice(&pixel_two);
        let mut palette_rle = vec![0x82];
        palette_rle.extend_from_slice(&pixel_zero);
        palette_rle.extend_from_slice(&pixel_one);
        palette_rle.push(0x03);

        let mut invalid_palette_three = palette_three.clone();
        invalid_palette_three.push(0xc0);
        let mut truncated_run = vec![0x80];
        truncated_run.extend_from_slice(&pixel_zero);
        let mut overrun_run = truncated_run.clone();
        overrun_run.push(1);
        let mut trailing = vec![0x01];
        trailing.extend_from_slice(&pixel_zero);
        trailing.push(0xff);

        let cases = [
            (1, 1, vec![0x11]),
            (3, 1, palette_two),
            (3, 1, invalid_palette_three),
            (1, 1, truncated_run),
            (1, 1, overrun_run),
            (1, 1, palette_rle),
            (1, 1, trailing),
        ];
        for (width, height, data) in cases {
            let mut framebuffer = VncFrameBuffer::new(4, 4, 1024).expect("framebuffer");
            let error = decode_zrle_tiles(&mut framebuffer, &data, 0, 0, width, height)
                .expect_err("invalid ZRLE tile");
            assert!(matches!(error, VncError::Protocol(_)), "{error:?}");
        }
    }

    #[test]
    fn keysyms_cover_text_and_common_special_keys() {
        assert_eq!(keysym_for_char('A'), Some(0x41));
        assert_eq!(keysym_for_char('\n'), None);
        assert_eq!(keysym_for_key("Enter"), Some(0xff0d));
        assert_eq!(keysym_for_key("F12"), Some(0xffc9));
        assert_eq!(keysym_for_key("unknown"), None);
    }
}

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TransportError {
    #[error("SSH 端点格式无效")]
    InvalidEndpoint,
    #[error("SSH 认证凭据格式无效")]
    InvalidCredentials,
    #[error("SSH 主机密钥指纹格式无效")]
    InvalidHostKeyFingerprint,
    #[error("节点 {host}:{port} 尚无受信任的 SSH 主机密钥")]
    HostKeyUnknown { host: String, port: u16 },
    #[error("known_hosts 文件不安全: {0}")]
    UnsafeKnownHosts(String),
    #[error("known_hosts 文件超过安全上限")]
    KnownHostsTooLarge,
    #[error("SSH 私钥文件不安全: {0}")]
    UnsafePrivateKey(String),
    #[error("目标地址无效")]
    InvalidTarget,
    #[error("SSH 主机密钥不匹配：期望 {expected}，实际 {actual}")]
    HostKeyMismatch { expected: String, actual: String },
    #[error("SSH 连接超时")]
    ConnectTimeout,
    #[error("SSH 握手或认证超时")]
    HandshakeTimeout,
    #[error("SSH 认证失败")]
    AuthenticationFailed,
    #[error("SSH agent 不可用")]
    SshAgentUnavailable,
    #[error("当前平台不支持 SSH agent 认证")]
    SshAgentUnsupported,
    #[error("SSH agent 协议错误")]
    SshAgentProtocol,
    #[error("SSH agent 中没有可用身份")]
    SshAgentNoIdentities,
    #[error("SSH agent 中未找到指定身份公钥")]
    SshAgentIdentityNotFound,
    #[error("SSH keyboard-interactive 认证被服务端拒绝")]
    KeyboardInteractiveRejected,
    #[error("SSH keyboard-interactive 响应器失败")]
    KeyboardInteractiveResponderFailed,
    #[error("SSH keyboard-interactive 响应数量或长度无效")]
    KeyboardInteractiveInvalidResponse,
    #[error("SSH keyboard-interactive 轮数或提示数量超过安全上限")]
    KeyboardInteractiveLimitExceeded,
    #[error("FTP 协议错误: {0}")]
    FtpProtocol(String),
    #[error("FTP 配置无效: {0}")]
    FtpInvalidConfig(String),
    #[error("FTP 服务端返回错误码 {code}")]
    FtpServer { code: u16 },
    #[error("FTP 认证失败")]
    FtpAuthenticationFailed,
    #[error("FTP 路径无效")]
    FtpInvalidPath,
    #[error("FTP 传输超过大小上限")]
    FtpTransferTooLarge,
    #[error("FTP 操作超时")]
    FtpTimeout,
    #[error("FTP TLS 校验或握手失败")]
    FtpTls,
    #[error("FTP FTPS 必需但服务端拒绝或不可用")]
    FtpTlsRequired,
    #[error("FTP 仅支持被动模式")]
    FtpUnsupportedMode,
    #[error("FTP I/O 错误: {0}")]
    FtpIo(String),
    #[error("Telnet 协议错误: {0}")]
    TelnetProtocol(String),
    #[error("Telnet 配置无效: {0}")]
    TelnetInvalidConfig(String),
    #[error("Telnet 操作超时")]
    TelnetTimeout,
    #[error("Telnet 缓冲区超过大小上限")]
    TelnetBufferLimit,
    #[error("Telnet I/O 错误: {0}")]
    TelnetIo(String),
    #[error("SSH 操作已取消")]
    Cancelled,
    #[error("SSH 连接已关闭")]
    Closed,
    #[error("SSH 通道打开失败: {0}")]
    ChannelOpenFailed(String),
    #[error("SOCKS5 协议错误: {0}")]
    SocksProtocol(String),
    #[error("SOCKS5 请求被拒绝，响应码 {0}")]
    SocksRejected(u8),
    #[error("SOCKS5 活动连接数量已达上限")]
    ConnectionLimitReached,
    #[error("未找到节点 {0} 的 SSH 连接配置")]
    UnknownMachine(String),
    #[error("节点当前离线")]
    MachineOffline,
    #[error("跳板机 SSH 连接尚未实现")]
    ProxyJumpUnsupported,
    #[error("出站代理配置无效: {0}")]
    OutboundProxyInvalid(String),
    #[error("无法连接出站代理: {0}")]
    OutboundProxyConnect(String),
    #[error("出站代理协议错误: {0}")]
    OutboundProxyProtocol(String),
    #[error("未找到跳板机节点: {hop}")]
    ProxyJumpMissing { hop: String },
    #[error("跳板机节点匹配不唯一: {hop}")]
    ProxyJumpAmbiguous { hop: String },
    #[error("跳板机链路存在环或重复节点: {hop}")]
    ProxyJumpCycle { hop: String },
    #[error("跳板机链路超过 {max} 级上限")]
    ProxyJumpLimitExceeded { max: usize },
    #[error("远端文件已发生变化: {0}")]
    SftpConflict(String),
    #[error("远端文件超过大小上限 ({0} 字节)")]
    SftpTooLarge(u64),
    #[error("SSH 协议错误: {0}")]
    Ssh(String),
    #[error("I/O 错误: {0}")]
    Io(String),
}

impl TransportError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidEndpoint
            | Self::InvalidCredentials
            | Self::InvalidHostKeyFingerprint
            | Self::InvalidTarget => "INVALID_ARGUMENT",
            Self::HostKeyMismatch { .. } => "SSH_HOST_KEY_MISMATCH",
            Self::HostKeyUnknown { .. } => "SSH_HOST_KEY_UNKNOWN",
            Self::UnsafeKnownHosts(_) => "SSH_KNOWN_HOSTS_UNSAFE",
            Self::KnownHostsTooLarge => "SSH_KNOWN_HOSTS_TOO_LARGE",
            Self::UnsafePrivateKey(_) => "SSH_PRIVATE_KEY_UNSAFE",
            Self::ConnectTimeout | Self::HandshakeTimeout => "SSH_TIMEOUT",
            Self::AuthenticationFailed => "SSH_AUTH_FAILED",
            Self::SshAgentUnavailable => "SSH_AGENT_UNAVAILABLE",
            Self::SshAgentUnsupported => "SSH_AGENT_UNSUPPORTED",
            Self::SshAgentProtocol => "SSH_AGENT_PROTOCOL_ERROR",
            Self::SshAgentNoIdentities => "SSH_AGENT_NO_IDENTITIES",
            Self::SshAgentIdentityNotFound => "SSH_AGENT_IDENTITY_NOT_FOUND",
            Self::KeyboardInteractiveRejected => "SSH_KEYBOARD_INTERACTIVE_REJECTED",
            Self::KeyboardInteractiveResponderFailed => "SSH_KEYBOARD_INTERACTIVE_RESPONDER_FAILED",
            Self::KeyboardInteractiveInvalidResponse => "SSH_KEYBOARD_INTERACTIVE_INVALID_RESPONSE",
            Self::KeyboardInteractiveLimitExceeded => "SSH_KEYBOARD_INTERACTIVE_LIMIT_EXCEEDED",
            Self::FtpProtocol(_) => "FTP_PROTOCOL_ERROR",
            Self::FtpInvalidConfig(_) => "FTP_INVALID_CONFIG",
            Self::FtpServer { .. } => "FTP_SERVER_ERROR",
            Self::FtpAuthenticationFailed => "FTP_AUTH_FAILED",
            Self::FtpInvalidPath => "FTP_INVALID_PATH",
            Self::FtpTransferTooLarge => "FTP_TRANSFER_TOO_LARGE",
            Self::FtpTimeout => "FTP_TIMEOUT",
            Self::FtpTls => "FTP_TLS_ERROR",
            Self::FtpTlsRequired => "FTP_TLS_REQUIRED",
            Self::FtpUnsupportedMode => "FTP_MODE_UNSUPPORTED",
            Self::FtpIo(_) => "FTP_IO_ERROR",
            Self::TelnetProtocol(_) => "TELNET_PROTOCOL_ERROR",
            Self::TelnetInvalidConfig(_) => "TELNET_INVALID_CONFIG",
            Self::TelnetTimeout => "TELNET_TIMEOUT",
            Self::TelnetBufferLimit => "TELNET_BUFFER_LIMIT",
            Self::TelnetIo(_) => "TELNET_IO_ERROR",
            Self::Cancelled | Self::Closed => "SSH_ABORTED",
            Self::ChannelOpenFailed(_) => "SSH_CHANNEL_OPEN_FAILED",
            Self::SocksProtocol(_) | Self::SocksRejected(_) => "SOCKS_PROTOCOL_ERROR",
            Self::ConnectionLimitReached => "SOCKS_CONNECTION_LIMIT",
            Self::UnknownMachine(_) => "MACHINE_NOT_FOUND",
            Self::MachineOffline => "MACHINE_OFFLINE",
            Self::ProxyJumpUnsupported => "SSH_PROXY_JUMP_UNSUPPORTED",
            Self::OutboundProxyInvalid(_) => "SSH_OUTBOUND_PROXY_INVALID",
            Self::OutboundProxyConnect(_) => "SSH_OUTBOUND_PROXY_CONNECT_FAILED",
            Self::OutboundProxyProtocol(_) => "SSH_OUTBOUND_PROXY_PROTOCOL_ERROR",
            Self::ProxyJumpMissing { .. } => "SSH_PROXY_JUMP_MISSING",
            Self::ProxyJumpAmbiguous { .. } => "SSH_PROXY_JUMP_AMBIGUOUS",
            Self::ProxyJumpCycle { .. } => "SSH_PROXY_JUMP_CYCLE",
            Self::ProxyJumpLimitExceeded { .. } => "SSH_PROXY_JUMP_LIMIT",
            Self::SftpConflict(_) => "SFTP_CONFLICT",
            Self::SftpTooLarge(_) => "SFTP_TOO_LARGE",
            Self::Ssh(_) => "SSH_PROTOCOL_ERROR",
            Self::Io(_) => "SSH_IO_ERROR",
        }
    }
}

impl From<russh::Error> for TransportError {
    fn from(error: russh::Error) -> Self {
        Self::Ssh(error.to_string())
    }
}

impl From<std::io::Error> for TransportError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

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
            Self::Cancelled | Self::Closed => "SSH_ABORTED",
            Self::ChannelOpenFailed(_) => "SSH_CHANNEL_OPEN_FAILED",
            Self::SocksProtocol(_) | Self::SocksRejected(_) => "SOCKS_PROTOCOL_ERROR",
            Self::ConnectionLimitReached => "SOCKS_CONNECTION_LIMIT",
            Self::UnknownMachine(_) => "MACHINE_NOT_FOUND",
            Self::MachineOffline => "MACHINE_OFFLINE",
            Self::ProxyJumpUnsupported => "SSH_PROXY_JUMP_UNSUPPORTED",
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

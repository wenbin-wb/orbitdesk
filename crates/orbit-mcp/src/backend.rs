use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpBackendError {
    pub code: String,
    pub message: String,
}

impl McpBackendError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn unsupported(tool: &str) -> Self {
        Self::new("UNSUPPORTED", format!("Backend does not implement {tool}"))
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new("INVALID_ARGUMENT", message)
    }

    pub fn not_found(resource: &str) -> Self {
        Self::new("NOT_FOUND", format!("{resource} was not found"))
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ListHostsRequest {
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ListSessionsRequest {
    #[serde(default)]
    pub host_id: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TerminalStartRequest {
    pub host_id: String,
    pub command: String,
    #[serde(default)]
    pub cwd: Option<String>,
}

impl std::fmt::Debug for TerminalStartRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalStartRequest")
            .field("host_id", &self.host_id)
            .field("command", &"[REDACTED]")
            .field("cwd", &self.cwd.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TerminalPollRequest {
    pub task_id: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub max_bytes: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TerminalStopRequest {
    pub task_id: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ForwardListRequest {
    #[serde(default)]
    pub host_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ForwardMode {
    Local,
    Remote,
    Socks5,
    HttpConnect,
    RemoteSocks5,
}

impl ForwardMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::Socks5 => "socks5",
            Self::HttpConnect => "http_connect",
            Self::RemoteSocks5 => "remote_socks5",
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ForwardCreateRequest {
    pub host_id: String,
    pub mode: ForwardMode,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub listen_host: Option<String>,
    #[serde(default)]
    pub listen_port: Option<u16>,
    pub target_host: String,
    pub target_port: u16,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ForwardIdRequest {
    pub forward_id: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FileReadRequest {
    pub host_id: String,
    pub path: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub max_bytes: Option<u32>,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FileWriteRequest {
    pub host_id: String,
    pub path: String,
    pub content: String,
    #[serde(default)]
    pub create_parents: Option<bool>,
    #[serde(default)]
    pub expected_revision: Option<String>,
}

impl std::fmt::Debug for FileWriteRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FileWriteRequest")
            .field("host_id", &self.host_id)
            .field("path", &"[REDACTED]")
            .field("content", &"[REDACTED]")
            .field("create_parents", &self.create_parents)
            .field("expected_revision", &self.expected_revision)
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LocalProxyRequest {
    pub host_id: String,
    #[serde(default)]
    pub remote_port: Option<u16>,
}

#[async_trait]
pub trait McpBackend: Send + Sync {
    async fn list_hosts(&self, _request: ListHostsRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("list_hosts"))
    }

    async fn list_sessions(&self, _request: ListSessionsRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("list_sessions"))
    }

    async fn terminal_start(
        &self,
        _request: TerminalStartRequest,
    ) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("terminal_start"))
    }

    async fn terminal_poll(&self, _request: TerminalPollRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("terminal_poll"))
    }

    async fn terminal_stop(&self, _request: TerminalStopRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("terminal_stop"))
    }

    async fn forward_list(&self, _request: ForwardListRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("forward_list"))
    }

    async fn forward_create(
        &self,
        _request: ForwardCreateRequest,
    ) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("forward_create"))
    }

    async fn forward_start(&self, _request: ForwardIdRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("forward_start"))
    }

    async fn forward_stop(&self, _request: ForwardIdRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("forward_stop"))
    }

    async fn forward_remove(&self, _request: ForwardIdRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("forward_remove"))
    }

    async fn read_file(&self, _request: FileReadRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("read_file"))
    }

    async fn write_file(&self, _request: FileWriteRequest) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("write_file"))
    }

    async fn local_proxy_status(
        &self,
        _request: LocalProxyRequest,
    ) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("local_proxy_status"))
    }

    async fn local_proxy_test(
        &self,
        _request: LocalProxyRequest,
    ) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("local_proxy_test"))
    }

    async fn local_proxy_start(
        &self,
        _request: LocalProxyRequest,
    ) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("local_proxy_start"))
    }

    async fn local_proxy_stop(
        &self,
        _request: LocalProxyRequest,
    ) -> Result<Value, McpBackendError> {
        Err(McpBackendError::unsupported("local_proxy_stop"))
    }

    async fn shutdown(&self) {}
}

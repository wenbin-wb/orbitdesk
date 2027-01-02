use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::McpBackendError;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAccessLevel {
    #[default]
    Observe,
    Ask,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpRisk {
    ReadOnly,
    Write,
    Destructive,
}

#[derive(Clone, PartialEq, Eq)]
pub struct McpAuthorizationRequest {
    pub tool: String,
    pub risk: McpRisk,
    pub arguments: Value,
}

impl fmt::Debug for McpAuthorizationRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpAuthorizationRequest")
            .field("tool", &self.tool)
            .field("risk", &self.risk)
            .field("arguments", &"[REDACTED]")
            .finish()
    }
}

#[async_trait]
pub trait McpAuthorizer: Send + Sync {
    async fn authorize(&self, request: &McpAuthorizationRequest) -> Result<bool, McpBackendError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAuditOutcome {
    Allowed,
    Denied,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAuditEvent {
    pub timestamp_ms: i64,
    pub tool: String,
    pub risk: McpRisk,
    pub outcome: McpAuditOutcome,
    pub error_code: Option<String>,
}

impl McpAuditEvent {
    pub fn new(tool: impl Into<String>, risk: McpRisk, outcome: McpAuditOutcome) -> Self {
        Self {
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
                .unwrap_or(0),
            tool: tool.into(),
            risk,
            outcome,
            error_code: None,
        }
    }

    pub fn with_error_code(mut self, code: impl Into<String>) -> Self {
        self.error_code = Some(code.into());
        self
    }
}

#[async_trait]
pub trait McpAuditSink: Send + Sync {
    async fn record(&self, event: McpAuditEvent);
}

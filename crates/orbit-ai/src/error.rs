use thiserror::Error;

pub type AiResult<T> = Result<T, AiError>;

#[derive(Debug, Error)]
pub enum AiError {
    #[error("invalid AI provider configuration: {0}")]
    InvalidConfig(String),
    #[error("invalid AI URL: {0}")]
    InvalidUrl(String),
    #[error("AI request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("AI provider returned HTTP {status}: {message}")]
    HttpStatus { status: u16, message: String },
    #[error("AI provider returned an invalid response: {0}")]
    InvalidResponse(String),
    #[error("AI SSE stream is invalid: {0}")]
    InvalidSse(String),
    #[error("AI request was cancelled")]
    Cancelled,
    #[error("invalid AI session: {0}")]
    InvalidSession(String),
    #[error("invalid tool call: {0}")]
    InvalidToolCall(String),
    #[error("tool approval request was not found: {0}")]
    ApprovalNotFound(String),
    #[error("AI tool loop exceeded the {max} round limit")]
    TooManyToolRounds { max: u8 },
    #[error("invalid tool policy: {0}")]
    InvalidToolPolicy(String),
    #[error("invalid custom tool template: {0}")]
    InvalidCustomTool(String),
    #[error("invalid knowledge base data: {0}")]
    InvalidKnowledge(String),
    #[error("session export failed: {0}")]
    Export(String),
}

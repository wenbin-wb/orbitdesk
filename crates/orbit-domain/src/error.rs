use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    InvalidArgument,
    WorkspaceLocked,
    NotFound,
    Conflict,
    Internal,
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            Self::InvalidArgument => "INVALID_ARGUMENT",
            Self::WorkspaceLocked => "WORKSPACE_LOCKED",
            Self::NotFound => "NOT_FOUND",
            Self::Conflict => "CONFLICT",
            Self::Internal => "INTERNAL",
        };
        formatter.write_str(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("{code}: {message}")]
pub struct OrbitError {
    pub code: ErrorCode,
    pub message: String,
    pub retryable: bool,
}

impl OrbitError {
    pub fn new(code: ErrorCode, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code,
            message: message.into(),
            retryable,
        }
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidArgument, message, false)
    }

    pub fn workspace_locked() -> Self {
        Self::new(ErrorCode::WorkspaceLocked, "工作区已锁定", false)
    }

    pub fn not_found(resource: &str, id: &str) -> Self {
        Self::new(
            ErrorCode::NotFound,
            format!("{resource}不存在: {id}"),
            false,
        )
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message, false)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_have_stable_wire_names() {
        let error = OrbitError::workspace_locked();
        assert_eq!(error.code, ErrorCode::WorkspaceLocked);
        assert_eq!(error.message, "工作区已锁定");
        assert!(!error.retryable);

        let json = serde_json::to_string(&error).expect("serialize error");
        assert!(json.contains("\"WORKSPACE_LOCKED\""));
    }
}

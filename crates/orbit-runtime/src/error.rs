use std::path::PathBuf;

use orbit_domain::{ErrorCode, OrbitError};
use orbit_platform::browser_manager::BrowserManagerError;
use orbit_storage::{StorageError, VaultError};
use orbit_sync::EnvelopeError;
use orbit_transport::TransportError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("{action} failed for {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("unsafe or invalid path: {path}: {reason}")]
    InvalidPath { path: PathBuf, reason: String },
    #[error("legacy workspace is invalid: {0}")]
    InvalidLegacy(String),
    #[error("workspace security metadata is invalid: {0}")]
    InvalidSecurity(String),
    #[error("workspace password is incorrect")]
    PasswordIncorrect,
    #[error("workspace data key is missing")]
    DataKeyMissing,
    #[error("workspace is locked")]
    Locked,
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("workspace operation failed: {0}")]
    Domain(#[from] OrbitError),
    #[error("workspace storage failed: {0}")]
    Storage(#[from] StorageError),
    #[error("workspace vault failed: {0}")]
    Vault(#[from] VaultError),
    #[error("browser operation failed: {0}")]
    Browser(#[from] BrowserManagerError),
    #[error("SSH transport failed: {0}")]
    Transport(#[from] TransportError),
    #[error("runtime internal error: {0}")]
    Internal(String),
    #[error("backup operation failed: {0}")]
    Backup(#[from] EnvelopeError),
}

impl RuntimeError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io { .. } => "RUNTIME_IO",
            Self::InvalidPath { .. } => "RUNTIME_INVALID_PATH",
            Self::InvalidLegacy(_) => "LEGACY_WORKSPACE_INVALID",
            Self::InvalidSecurity(_) => "WORKSPACE_SECURITY_INVALID",
            Self::PasswordIncorrect => "WORKSPACE_PASSWORD_INCORRECT",
            Self::DataKeyMissing => "WORKSPACE_KEY_MISSING",
            Self::Locked => "WORKSPACE_LOCKED",
            Self::InvalidArgument(_) => "INVALID_ARGUMENT",
            Self::Domain(error) => error_code(error.code),
            Self::Storage(error) => error.code(),
            Self::Vault(error) => error.code(),
            Self::Browser(error) => error.code(),
            Self::Transport(error) => error.code(),
            Self::Backup(error) => error.code(),
            Self::Internal(_) => "INTERNAL",
        }
    }

    pub(crate) fn io(
        action: &'static str,
        path: impl Into<PathBuf>,
        source: std::io::Error,
    ) -> Self {
        Self::Io {
            action,
            path: path.into(),
            source,
        }
    }

    pub(crate) fn invalid_path(path: impl Into<PathBuf>, reason: impl Into<String>) -> Self {
        Self::InvalidPath {
            path: path.into(),
            reason: reason.into(),
        }
    }
}

fn error_code(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::InvalidArgument => "INVALID_ARGUMENT",
        ErrorCode::WorkspaceLocked => "WORKSPACE_LOCKED",
        ErrorCode::NotFound => "NOT_FOUND",
        ErrorCode::Conflict => "CONFLICT",
        ErrorCode::Internal => "INTERNAL",
    }
}

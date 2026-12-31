use std::path::PathBuf;

use thiserror::Error;

use crate::vault::VaultError;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("database schema version {found} is newer than supported version {supported}")]
    UnsupportedSchema { found: i64, supported: i64 },
    #[error("{message}")]
    InvalidLegacyData { code: &'static str, message: String },
    #[error("legacy workspace already imported with different content: {existing_sha256}")]
    WorkspaceAlreadyImported { existing_sha256: String },
    #[error("backup destination already exists: {0}")]
    DestinationExists(PathBuf),
    #[error("source and destination paths must differ")]
    SourceDestinationSame,
    #[error("database path must be a regular file: {0}")]
    InvalidDatabaseFile(PathBuf),
    #[error("database validation failed for {path}: {reason}")]
    InvalidDatabase { path: PathBuf, reason: String },
    #[error("workspace security section '{section}' is invalid: {reason}")]
    InvalidSecurityData { section: String, reason: String },
    #[error("legacy import is {actual} bytes, exceeding the {limit} byte limit")]
    LegacyTooLarge { limit: usize, actual: usize },
    #[error("path is not valid UTF-8: {0}")]
    NonUtf8Path(PathBuf),
}

impl StorageError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Vault(error) => error.code(),
            Self::Io(_) => "STORAGE_IO",
            Self::Sqlite(_) => "STORAGE_SQLITE",
            Self::Json(_) => "STORAGE_JSON",
            Self::UnsupportedSchema { .. } => "STORAGE_SCHEMA_TOO_NEW",
            Self::InvalidLegacyData { code, .. } => code,
            Self::WorkspaceAlreadyImported { .. } => "WORKSPACE_ALREADY_IMPORTED",
            Self::DestinationExists(_) => "BACKUP_DESTINATION_EXISTS",
            Self::SourceDestinationSame => "BACKUP_SOURCE_DESTINATION_SAME",
            Self::InvalidDatabaseFile(_) => "INVALID_DATABASE_FILE",
            Self::InvalidDatabase { .. } => "INVALID_DATABASE",
            Self::InvalidSecurityData { .. } => "WORKSPACE_SECURITY_INVALID",
            Self::LegacyTooLarge { .. } => "LEGACY_TOO_LARGE",
            Self::NonUtf8Path(_) => "PATH_NOT_UTF8",
        }
    }

    pub(crate) fn invalid_legacy(code: &'static str, message: impl Into<String>) -> StorageError {
        Self::InvalidLegacyData {
            code,
            message: message.into(),
        }
    }
}

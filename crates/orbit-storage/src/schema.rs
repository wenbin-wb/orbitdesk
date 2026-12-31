use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use crate::error::StorageError;

pub const SCHEMA_VERSION: i64 = 1;

const MIGRATION_ONE: &str = r#"
CREATE TABLE schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at_ms INTEGER NOT NULL
);

CREATE TABLE legacy_documents (
    sha256 TEXT PRIMARY KEY,
    source_path TEXT,
    source_schema INTEGER,
    raw_json TEXT NOT NULL,
    byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
    known_sections_json TEXT NOT NULL,
    unknown_sections_json TEXT NOT NULL,
    imported_at_ms INTEGER NOT NULL
);

CREATE TABLE workspaces (
    id TEXT PRIMARY KEY CHECK (id = 'default'),
    schema_version INTEGER NOT NULL,
    source_sha256 TEXT REFERENCES legacy_documents(sha256),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE import_audits (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    document_sha256 TEXT NOT NULL REFERENCES legacy_documents(sha256),
    source_path TEXT,
    mode TEXT NOT NULL CHECK (mode IN ('reject_existing', 'replace')),
    already_imported INTEGER NOT NULL CHECK (already_imported IN (0, 1)),
    app_version TEXT,
    imported_at_ms INTEGER NOT NULL,
    report_json TEXT NOT NULL
);

CREATE TABLE machines (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    username TEXT NOT NULL,
    auth_type TEXT NOT NULL,
    group_id TEXT NOT NULL DEFAULT '',
    is_top INTEGER NOT NULL CHECK (is_top IN (0, 1)),
    position INTEGER NOT NULL,
    document_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE workspace_sections (
    section TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('known', 'unknown')),
    payload_json TEXT NOT NULL,
    item_count INTEGER,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX idx_machines_order ON machines(is_top DESC, position ASC, id ASC);
CREATE INDEX idx_import_audits_document ON import_audits(document_sha256, imported_at_ms DESC);
"#;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub fn configure_connection(conn: &Connection, enable_wal: bool) -> Result<(), StorageError> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA synchronous = NORMAL;",
    )?;
    if enable_wal {
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(StorageError::InvalidDatabase {
                path: std::path::PathBuf::new(),
                reason: format!("failed to enable WAL journal mode, got '{mode}'"),
            });
        }
    }
    Ok(())
}

pub fn migrate(conn: &mut Connection) -> Result<(), StorageError> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current > SCHEMA_VERSION {
        return Err(StorageError::UnsupportedSchema {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }
    if current == SCHEMA_VERSION {
        verify_schema_version_row(conn, current)?;
        return Ok(());
    }

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(MIGRATION_ONE)?;
    let now = now_ms();
    tx.execute(
        "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms) VALUES (?1, ?2)",
        rusqlite::params![SCHEMA_VERSION, now],
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.execute(
        "INSERT OR IGNORE INTO workspaces(
            id, schema_version, source_sha256, created_at_ms, updated_at_ms
         ) VALUES ('default', ?1, NULL, ?2, ?2)",
        rusqlite::params![SCHEMA_VERSION, now],
    )?;
    tx.commit()?;
    Ok(())
}

fn verify_schema_version_row(conn: &Connection, current: i64) -> Result<(), StorageError> {
    let recorded: Option<i64> = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .optional()?
        .flatten();
    if recorded != Some(current) {
        return Err(StorageError::InvalidDatabase {
            path: std::path::PathBuf::new(),
            reason: format!(
                "schema_migrations max version {recorded:?} does not match user_version {current}"
            ),
        });
    }
    Ok(())
}

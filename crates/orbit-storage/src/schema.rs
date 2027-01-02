use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use crate::error::StorageError;

pub const SCHEMA_VERSION: i64 = 4;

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

const MIGRATION_TWO_NOTES: &str = r#"
CREATE TABLE note_folders (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    parent_id TEXT REFERENCES note_folders(id) ON DELETE SET NULL,
    position INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE notes (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    body_encrypted TEXT NOT NULL,
    folder_id TEXT REFERENCES note_folders(id) ON DELETE SET NULL,
    host_id TEXT NOT NULL DEFAULT '',
    local_path TEXT NOT NULL DEFAULT '',
    is_pinned INTEGER NOT NULL CHECK (is_pinned IN (0, 1)),
    is_favorite INTEGER NOT NULL CHECK (is_favorite IN (0, 1)),
    position INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    last_viewed_at_ms INTEGER
);

CREATE UNIQUE INDEX idx_note_folders_unique_name
    ON note_folders(COALESCE(parent_id, ''), name COLLATE NOCASE);
CREATE INDEX idx_note_folders_parent
    ON note_folders(parent_id, position ASC, id ASC);
CREATE INDEX idx_notes_folder
    ON notes(folder_id, is_pinned DESC, updated_at_ms DESC, id ASC);
CREATE INDEX idx_notes_host
    ON notes(host_id, updated_at_ms DESC, id ASC);
CREATE INDEX idx_notes_recent
    ON notes(is_pinned DESC, updated_at_ms DESC, id ASC);
"#;

const MIGRATION_THREE_NOTE_TAGS: &str = r#"
CREATE TABLE note_tags (
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    tag TEXT NOT NULL COLLATE NOCASE,
    PRIMARY KEY (note_id, tag)
);

CREATE INDEX idx_note_tags_tag
    ON note_tags(tag COLLATE NOCASE, note_id);
"#;

const MIGRATION_FOUR_TRASH: &str = r#"
CREATE TABLE trash_entries (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('file', 'directory', 'note', 'link', 'other')),
    original_path TEXT NOT NULL,
    stored_relative_path TEXT NOT NULL UNIQUE,
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    deleted_at_ms INTEGER NOT NULL CHECK (deleted_at_ms > 0),
    expires_at_ms INTEGER,
    source_node_id TEXT,
    tags_json TEXT NOT NULL DEFAULT '[]',
    remark TEXT NOT NULL DEFAULT ''
);

CREATE TABLE trash_policies (
    scope TEXT PRIMARY KEY CHECK (scope = 'default'),
    retention_days INTEGER NOT NULL CHECK (retention_days BETWEEN 1 AND 3650),
    max_total_bytes INTEGER CHECK (max_total_bytes IS NULL OR max_total_bytes >= 0),
    max_entries INTEGER CHECK (max_entries IS NULL OR max_entries > 0),
    auto_purge_expired INTEGER NOT NULL CHECK (auto_purge_expired IN (0, 1)),
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX idx_trash_deleted
    ON trash_entries(deleted_at_ms DESC, id ASC);
CREATE INDEX idx_trash_expiry
    ON trash_entries(expires_at_ms ASC, id ASC);
CREATE INDEX idx_trash_source
    ON trash_entries(source_node_id, deleted_at_ms DESC, id ASC);
CREATE INDEX idx_trash_kind
    ON trash_entries(kind, deleted_at_ms DESC, id ASC);

INSERT OR IGNORE INTO trash_policies(
    scope, retention_days, max_total_bytes, max_entries, auto_purge_expired, updated_at_ms
) VALUES ('default', 30, 5368709120, 5000, 1, 0);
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
    let now = now_ms();
    if current < 1 {
        tx.execute_batch(MIGRATION_ONE)?;
        record_migration(&tx, 1, now)?;
    }
    if current < 2 {
        tx.execute_batch(MIGRATION_TWO_NOTES)?;
        record_migration(&tx, 2, now)?;
    }
    if current < 3 {
        tx.execute_batch(MIGRATION_THREE_NOTE_TAGS)?;
        record_migration(&tx, 3, now)?;
    }
    if current < 4 {
        tx.execute_batch(MIGRATION_FOUR_TRASH)?;
        record_migration(&tx, 4, now)?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.execute(
        "INSERT OR IGNORE INTO workspaces(
            id, schema_version, source_sha256, created_at_ms, updated_at_ms
         ) VALUES ('default', ?1, NULL, ?2, ?2)",
        rusqlite::params![SCHEMA_VERSION, now],
    )?;
    tx.execute(
        "UPDATE workspaces
         SET schema_version = ?1, updated_at_ms = ?2
         WHERE id = 'default'",
        rusqlite::params![SCHEMA_VERSION, now],
    )?;
    tx.commit()?;
    Ok(())
}

fn record_migration(
    connection: &Connection,
    version: i64,
    applied_at_ms: i64,
) -> Result<(), StorageError> {
    connection.execute(
        "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms) VALUES (?1, ?2)",
        rusqlite::params![version, applied_at_ms],
    )?;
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

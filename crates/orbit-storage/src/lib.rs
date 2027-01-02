mod error;
mod legacy;
mod notes;
mod repository;
mod schema;
mod trash;
pub mod vault;

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Map, Value};

pub use error::StorageError;
pub use legacy::{
    BackupInfo, DEFAULT_MAX_LEGACY_BYTES, DatabaseInfo, ImportMode, ImportOptions, ImportReport,
};
use legacy::{ParsedLegacy, parse_legacy, read_legacy_file};
pub use repository::SqliteWorkspace;
pub use vault::{DataKey, SecretCodec, VaultEnvelope, VaultError};

pub const STORAGE_SCHEMA_VERSION: i64 = schema::SCHEMA_VERSION;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSecurity {
    pub password_hash: Option<String>,
    pub vault: Option<VaultEnvelope>,
}

const REQUIRED_TABLES: &[&str] = &[
    "schema_migrations",
    "legacy_documents",
    "workspaces",
    "import_audits",
    "machines",
    "settings",
    "workspace_sections",
];
const NOTE_TABLES_V2: &[&str] = &["note_folders", "notes"];
const NOTE_TABLES_V3: &[&str] = &["note_tags"];
const TRASH_TABLES_V4: &[&str] = &["trash_entries", "trash_policies"];

pub struct Storage {
    conn: Connection,
    path: Option<PathBuf>,
}

impl Storage {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = absolute_path(path.as_ref())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut conn = Connection::open(&path)?;
        schema::configure_connection(&conn, true)?;
        schema::migrate(&mut conn)?;
        Ok(Self {
            conn,
            path: Some(path),
        })
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let mut conn = Connection::open_in_memory()?;
        schema::configure_connection(&conn, false)?;
        schema::migrate(&mut conn)?;
        Ok(Self { conn, path: None })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn journal_mode(&self) -> Result<String, StorageError> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))?)
    }

    pub fn security_sections(&self) -> Result<WorkspaceSecurity, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT section, payload_json
             FROM workspace_sections
             WHERE section IN ('passwordHash', 'vault')",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut security = WorkspaceSecurity {
            password_hash: None,
            vault: None,
        };
        for row in rows {
            let (section, payload_json) = row?;
            let value: Value = serde_json::from_str(&payload_json).map_err(|error| {
                StorageError::InvalidSecurityData {
                    section: section.clone(),
                    reason: error.to_string(),
                }
            })?;
            match section.as_str() {
                "passwordHash" => {
                    security.password_hash = parse_password_hash_section(&value)?;
                }
                "vault" => {
                    security.vault = parse_vault_section(&value)?;
                }
                _ => {}
            }
        }
        Ok(security)
    }

    pub fn replace_security_sections(
        &mut self,
        password_hash: Option<&str>,
        vault: Option<&VaultEnvelope>,
    ) -> Result<(), StorageError> {
        let password_hash = match password_hash {
            Some(value) if value.trim().is_empty() => {
                return Err(StorageError::InvalidSecurityData {
                    section: "passwordHash".to_owned(),
                    reason: "password hash must not be empty".to_owned(),
                });
            }
            Some(value) => Some(value.trim().to_owned()),
            None => None,
        };
        if let Some(vault) = vault {
            vault.validate_format()?;
        }
        let vault_json = vault.map(serde_json::to_string).transpose()?;
        let now = schema::now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM workspace_sections WHERE section IN ('passwordHash', 'vault')",
            [],
        )?;
        if let Some(password_hash) = password_hash {
            let payload = serde_json::to_string(&Value::String(password_hash))?;
            tx.execute(
                "INSERT INTO workspace_sections(
                    section, kind, payload_json, item_count, updated_at_ms
                 ) VALUES ('passwordHash', 'known', ?1, NULL, ?2)",
                params![payload, now],
            )?;
        }
        if let Some(vault_json) = vault_json {
            tx.execute(
                "INSERT INTO workspace_sections(
                    section, kind, payload_json, item_count, updated_at_ms
                 ) VALUES ('vault', 'known', ?1, NULL, ?2)",
                params![vault_json, now],
            )?;
        }
        tx.execute(
            "UPDATE workspaces SET updated_at_ms = ?1 WHERE id = 'default'",
            params![now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn import_legacy_file(
        &mut self,
        path: impl AsRef<Path>,
        options: ImportOptions,
    ) -> Result<ImportReport, StorageError> {
        let path = path.as_ref();
        let bytes = read_legacy_file(path, options.max_bytes)?;
        let options = ImportOptions {
            source_path: options
                .source_path
                .or_else(|| Some(path.to_string_lossy().into_owned())),
            ..options
        };
        self.import_legacy_bytes(&bytes, options)
    }

    pub fn import_legacy_json(
        &mut self,
        raw_json: &str,
        options: ImportOptions,
    ) -> Result<ImportReport, StorageError> {
        self.import_legacy_bytes(raw_json.as_bytes(), options)
    }

    pub fn import_legacy_bytes(
        &mut self,
        raw_bytes: &[u8],
        options: ImportOptions,
    ) -> Result<ImportReport, StorageError> {
        let parsed = parse_legacy(raw_bytes, options.max_bytes)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_source: Option<String> = tx.query_row(
            "SELECT source_sha256 FROM workspaces WHERE id = 'default'",
            [],
            |row| row.get(0),
        )?;
        if current_source.as_deref() == Some(parsed.sha256.as_str()) {
            let (known_json, unknown_json, stored_schema, stored_path): (
                String,
                String,
                Option<i64>,
                Option<String>,
            ) = tx.query_row(
                "SELECT known_sections_json, unknown_sections_json, source_schema, source_path
                 FROM legacy_documents WHERE sha256 = ?1",
                params![&parsed.sha256],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            let (machine_count, setting_count, section_count) = table_counts(&tx)?;
            let report = ImportReport {
                document_id: parsed.sha256.clone(),
                source_sha256: parsed.sha256.clone(),
                source_path: options.source_path.or(stored_path),
                source_schema: stored_schema,
                app_version: options.app_version,
                already_imported: true,
                machine_count,
                group_count: parsed.group_count,
                setting_count,
                section_count,
                known_sections: serde_json::from_str(&known_json)?,
                unknown_sections: serde_json::from_str(&unknown_json)?,
                warnings: parsed.warnings,
            };
            insert_audit(&tx, &report, options.mode, schema::now_ms())?;
            tx.commit()?;
            return Ok(report);
        }

        if let Some(existing_sha256) = current_source
            && options.mode == ImportMode::RejectExisting
        {
            return Err(StorageError::WorkspaceAlreadyImported { existing_sha256 });
        }

        let now = schema::now_ms();
        let known_sections_json = serde_json::to_string(&parsed.known_sections)?;
        let unknown_sections_json = serde_json::to_string(&parsed.unknown_sections)?;
        tx.execute(
            "INSERT INTO legacy_documents(
                sha256, source_path, source_schema, raw_json, byte_length,
                known_sections_json, unknown_sections_json, imported_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(sha256) DO UPDATE SET
                source_path = excluded.source_path,
                source_schema = excluded.source_schema,
                raw_json = excluded.raw_json,
                byte_length = excluded.byte_length,
                known_sections_json = excluded.known_sections_json,
                unknown_sections_json = excluded.unknown_sections_json,
                imported_at_ms = excluded.imported_at_ms",
            params![
                &parsed.sha256,
                options.source_path.as_deref(),
                parsed.source_schema,
                &parsed.raw_json,
                i64::try_from(parsed.byte_length).unwrap_or(i64::MAX),
                &known_sections_json,
                &unknown_sections_json,
                now,
            ],
        )?;
        let updated = tx.execute(
            "UPDATE workspaces
             SET source_sha256 = ?1, schema_version = ?2, updated_at_ms = ?3
             WHERE id = 'default'",
            params![&parsed.sha256, STORAGE_SCHEMA_VERSION, now],
        )?;
        if updated != 1 {
            return Err(StorageError::InvalidDatabase {
                path: self.path.clone().unwrap_or_default(),
                reason: "default workspace row is missing".to_owned(),
            });
        }
        tx.execute_batch(
            "DELETE FROM workspace_sections;
             DELETE FROM settings;
             DELETE FROM machines;",
        )?;
        write_parsed_workspace(&tx, &parsed, now)?;

        let report = ImportReport {
            document_id: parsed.sha256.clone(),
            source_sha256: parsed.sha256.clone(),
            source_path: options.source_path,
            source_schema: parsed.source_schema,
            app_version: options.app_version,
            already_imported: false,
            machine_count: parsed.machines.len(),
            group_count: parsed.group_count,
            setting_count: parsed.settings.len(),
            section_count: parsed.sections.len(),
            known_sections: parsed.known_sections.clone(),
            unknown_sections: parsed.unknown_sections.clone(),
            warnings: parsed.warnings.clone(),
        };
        insert_audit(&tx, &report, options.mode, now)?;
        tx.commit()?;
        tracing::info!(
            document_id = %report.document_id,
            machines = report.machine_count,
            settings = report.setting_count,
            sections = report.section_count,
            "legacy workspace imported"
        );
        Ok(report)
    }

    pub fn machine_documents(&self) -> Result<Vec<Value>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT document_json FROM machines
             ORDER BY is_top DESC, position ASC, id ASC",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut machines = Vec::new();
        for row in rows {
            machines.push(serde_json::from_str(&row?)?);
        }
        Ok(machines)
    }

    pub fn settings_snapshot(&self) -> Result<Map<String, Value>, StorageError> {
        let mut statement = self
            .conn
            .prepare("SELECT key, value_json FROM settings ORDER BY key ASC")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut settings = Map::new();
        for row in rows {
            let (key, value_json) = row?;
            settings.insert(key, serde_json::from_str(&value_json)?);
        }
        Ok(settings)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<Value>, StorageError> {
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        value
            .map(|json| serde_json::from_str(&json).map_err(StorageError::from))
            .transpose()
    }

    pub fn sections(&self) -> Result<Vec<(String, String)>, StorageError> {
        let mut statement = self
            .conn
            .prepare("SELECT section, kind FROM workspace_sections ORDER BY section ASC")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    pub fn section_payload(&self, section: &str) -> Result<Option<Value>, StorageError> {
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM workspace_sections WHERE section = ?1",
                params![section],
                |row| row.get(0),
            )
            .optional()?;
        payload
            .map(|json| serde_json::from_str(&json).map_err(StorageError::from))
            .transpose()
    }

    pub fn source_sha256(&self) -> Result<Option<String>, StorageError> {
        Ok(self.conn.query_row(
            "SELECT source_sha256 FROM workspaces WHERE id = 'default'",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn audit_count(&self) -> Result<usize, StorageError> {
        table_count(&self.conn, "import_audits")
    }

    pub fn check_integrity(&self) -> Result<(), StorageError> {
        ensure_integrity(
            &self.conn,
            self.path.as_deref().unwrap_or_else(|| Path::new("")),
        )
    }

    pub fn backup_to(&self, destination: impl AsRef<Path>) -> Result<BackupInfo, StorageError> {
        let destination = absolute_path(destination.as_ref())?;
        if self.path.as_ref() == Some(&destination) {
            return Err(StorageError::SourceDestinationSame);
        }
        if path_exists(&destination)? {
            return Err(StorageError::DestinationExists(destination));
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        self.check_integrity()?;
        let temporary = sibling_temporary_path(&destination, "backup")?;
        let sql = format!(
            "VACUUM INTO '{}'",
            escape_sqlite_string(path_str(&temporary)?)
        );
        if let Err(error) = self.conn.execute_batch(&sql) {
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
        if path_exists(&destination)? {
            let _ = fs::remove_file(&temporary);
            return Err(StorageError::DestinationExists(destination));
        }
        restrict_file_permissions(&temporary)?;
        let database = match validate_database(&temporary) {
            Ok(info) => info,
            Err(error) => {
                let _ = fs::remove_file(&temporary);
                return Err(error);
            }
        };
        if let Err(error) = fs::rename(&temporary, &destination) {
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
        let file_size_bytes = fs::metadata(&destination)?.len();
        Ok(BackupInfo {
            path: destination,
            file_size_bytes,
            database,
        })
    }
}

pub fn validate_database(path: impl AsRef<Path>) -> Result<DatabaseInfo, StorageError> {
    let path = absolute_path(path.as_ref())?;
    let metadata = fs::symlink_metadata(&path)?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(StorageError::InvalidDatabaseFile(path));
    }
    let conn = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| invalid_database(&path, error.to_string()))?;
    ensure_integrity(&conn, &path)?;
    let schema_version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| invalid_database(&path, error.to_string()))?;
    if !(1..=STORAGE_SCHEMA_VERSION).contains(&schema_version) {
        return Err(invalid_database(
            &path,
            format!(
                "schema version {schema_version} is outside supported range 1..={STORAGE_SCHEMA_VERSION}"
            ),
        ));
    }
    ensure_required_tables(&conn, &path, schema_version)?;
    let (machine_count, setting_count, section_count) =
        table_counts(&conn).map_err(|error| invalid_database(&path, error.to_string()))?;
    Ok(DatabaseInfo {
        schema_version,
        integrity_ok: true,
        machine_count,
        setting_count,
        section_count,
    })
}

pub fn restore_backup_to(
    backup_path: impl AsRef<Path>,
    destination: impl AsRef<Path>,
) -> Result<DatabaseInfo, StorageError> {
    let backup_path = absolute_path(backup_path.as_ref())?;
    let destination = absolute_path(destination.as_ref())?;
    if backup_path == destination {
        return Err(StorageError::SourceDestinationSame);
    }
    validate_database(&backup_path)?;
    if path_exists(&destination)? {
        return Err(StorageError::DestinationExists(destination));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = sibling_temporary_path(&destination, "restore")?;
    let result = (|| -> Result<(), StorageError> {
        let mut source = fs::File::open(&backup_path)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut output = options.open(&temporary)?;
        restrict_file_permissions(&temporary)?;
        std::io::copy(&mut source, &mut output)?;
        output.sync_all()?;
        if path_exists(&destination)? {
            return Err(StorageError::DestinationExists(destination.clone()));
        }
        fs::rename(&temporary, &destination)?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    validate_database(&destination)
}

fn write_parsed_workspace(
    conn: &Connection,
    parsed: &ParsedLegacy,
    now_ms: i64,
) -> Result<(), StorageError> {
    {
        let mut statement = conn.prepare_cached(
            "INSERT INTO machines(
                id, name, host, port, username, auth_type, group_id,
                is_top, position, document_json, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?;
        for machine in &parsed.machines {
            statement.execute(params![
                &machine.id,
                &machine.name,
                &machine.host,
                machine.port,
                &machine.username,
                &machine.auth_type,
                &machine.group_id,
                i64::from(machine.is_top),
                machine.position,
                &machine.document_json,
                now_ms,
            ])?;
        }
    }
    {
        let mut statement = conn.prepare_cached(
            "INSERT INTO settings(key, value_json, updated_at_ms) VALUES (?1, ?2, ?3)",
        )?;
        for (key, value) in &parsed.settings {
            statement.execute(params![key, serde_json::to_string(value)?, now_ms])?;
        }
    }
    {
        let mut statement = conn.prepare_cached(
            "INSERT INTO workspace_sections(section, kind, payload_json, item_count, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for section in &parsed.sections {
            statement.execute(params![
                &section.name,
                section.kind.as_str(),
                &section.payload_json,
                section.item_count,
                now_ms,
            ])?;
        }
    }
    Ok(())
}

fn insert_audit(
    conn: &Connection,
    report: &ImportReport,
    mode: ImportMode,
    now_ms: i64,
) -> Result<(), StorageError> {
    let report_json = serde_json::to_string(report)?;
    conn.execute(
        "INSERT INTO import_audits(
            document_sha256, source_path, mode, already_imported,
            app_version, imported_at_ms, report_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            &report.source_sha256,
            report.source_path.as_deref(),
            mode.as_str(),
            i64::from(report.already_imported),
            report.app_version.as_deref(),
            now_ms,
            report_json,
        ],
    )?;
    Ok(())
}

fn table_counts(conn: &Connection) -> Result<(usize, usize, usize), StorageError> {
    Ok((
        table_count(conn, "machines")?,
        table_count(conn, "settings")?,
        table_count(conn, "workspace_sections")?,
    ))
}

fn table_count(conn: &Connection, table: &str) -> Result<usize, StorageError> {
    let sql = match table {
        "machines" => "SELECT COUNT(*) FROM machines",
        "settings" => "SELECT COUNT(*) FROM settings",
        "workspace_sections" => "SELECT COUNT(*) FROM workspace_sections",
        "import_audits" => "SELECT COUNT(*) FROM import_audits",
        _ => {
            return Err(StorageError::InvalidDatabase {
                path: PathBuf::new(),
                reason: format!("unknown table count request for '{table}'"),
            });
        }
    };
    let count: i64 = conn.query_row(sql, [], |row| row.get(0))?;
    Ok(usize::try_from(count).unwrap_or(0))
}

fn ensure_integrity(conn: &Connection, path: &Path) -> Result<(), StorageError> {
    let mut statement = conn
        .prepare("PRAGMA integrity_check")
        .map_err(|error| invalid_database(path, error.to_string()))?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| invalid_database(path, error.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| invalid_database(path, error.to_string()))?;
    if rows.as_slice() != ["ok"] {
        return Err(invalid_database(
            path,
            format!("integrity check returned: {}", rows.join("; ")),
        ));
    }
    Ok(())
}

fn ensure_required_tables(
    conn: &Connection,
    path: &Path,
    schema_version: i64,
) -> Result<(), StorageError> {
    let mut statement = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .map_err(|error| invalid_database(path, error.to_string()))?;
    let existing = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| invalid_database(path, error.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| invalid_database(path, error.to_string()))?;
    let mut required_tables = REQUIRED_TABLES.to_vec();
    if schema_version >= 2 {
        required_tables.extend_from_slice(NOTE_TABLES_V2);
    }
    if schema_version >= 3 {
        required_tables.extend_from_slice(NOTE_TABLES_V3);
    }
    if schema_version >= 4 {
        required_tables.extend_from_slice(TRASH_TABLES_V4);
    }
    for required in required_tables {
        if !existing.iter().any(|name| name.as_str() == required) {
            return Err(invalid_database(
                path,
                format!("required table '{required}' is missing"),
            ));
        }
    }
    Ok(())
}

fn invalid_database(path: &Path, reason: impl Into<String>) -> StorageError {
    StorageError::InvalidDatabase {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

fn absolute_path(path: &Path) -> Result<PathBuf, StorageError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

fn path_exists(path: &Path) -> Result<bool, StorageError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn path_str(path: &Path) -> Result<&str, StorageError> {
    path.to_str()
        .ok_or_else(|| StorageError::NonUtf8Path(path.to_path_buf()))
}

fn escape_sqlite_string(value: &str) -> String {
    value.replace('\'', "''")
}

fn sibling_temporary_path(target: &Path, label: &str) -> Result<PathBuf, StorageError> {
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            StorageError::invalid_legacy(
                "INVALID_TARGET_PATH",
                format!("target path has no valid file name: {}", target.display()),
            )
        })?;
    let parent = target
        .parent()
        .ok_or_else(|| StorageError::invalid_legacy("INVALID_TARGET_PATH", "missing parent"))?;
    let temp = parent.join(format!(
        ".{file_name}.{label}.{}.{}.tmp",
        std::process::id(),
        schema::now_ms()
    ));
    if path_exists(&temp)? {
        return Err(StorageError::DestinationExists(temp));
    }
    Ok(temp)
}

fn restrict_file_permissions(path: &Path) -> Result<(), StorageError> {
    restrict_private_path(path, false).map_err(StorageError::Io)?;
    Ok(())
}

/// Permission hardening for private files and directories.
///
/// Unix uses `0600` for files and `0700` for directories. Windows resets the
/// DACL, removes inherited entries, and grants full control only to the
/// current user's SID, SYSTEM, and Administrators through `icacls`.
pub fn restrict_private_path(path: &Path, directory: bool) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = if directory { 0o700 } else { 0o600 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(windows)]
    {
        use std::process::Command;
        use std::sync::OnceLock;

        static CURRENT_USER_SID: OnceLock<Result<String, String>> = OnceLock::new();

        fn run_icacls(
            command: &mut Command,
            path: &Path,
            step: &str,
        ) -> Result<(), std::io::Error> {
            let output = command.output()?;
            if output.status.success() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let detail = if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            };
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("icacls failed to {step} for {}: {detail}", path.display()),
            ))
        }

        let user_sid = CURRENT_USER_SID.get_or_init(|| {
            let output = Command::new("whoami")
                .args(["/user", "/fo", "csv", "/nh"])
                .output()
                .map_err(|error| format!("failed to resolve current Windows user SID: {error}"))?;
            if !output.status.success() {
                return Err(format!(
                    "whoami failed to resolve current Windows user SID: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            parse_windows_user_sid(&String::from_utf8_lossy(&output.stdout))
                .ok_or_else(|| "whoami returned no valid Windows user SID".to_owned())
        });
        let user_sid = user_sid.as_ref().map_err(|message| {
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, message.clone())
        })?;

        let suffix = if directory { ":(OI)(CI)F" } else { ":F" };
        let mut reset = Command::new("icacls");
        reset.arg(path).arg("/reset");
        run_icacls(&mut reset, path, "reset DACL")?;

        let mut grant = Command::new("icacls");
        grant.arg(path).arg("/inheritance:r");
        let user_principal = format!("*{user_sid}");
        for principal in [user_principal.as_str(), "*S-1-5-18", "*S-1-5-32-544"] {
            grant.arg("/grant:r").arg(format!("{principal}{suffix}"));
        }
        run_icacls(&mut grant, path, "restrict DACL")?;
    }
    #[cfg(not(any(unix, windows)))]
    let _ = (path, directory);
    Ok(())
}

#[cfg(any(test, windows))]
fn parse_windows_user_sid(output: &str) -> Option<String> {
    output.lines().rev().find_map(|line| {
        let (_, sid) = line.trim().rsplit_once(',')?;
        let sid = sid.trim().trim_matches('"');
        let components = sid.strip_prefix("S-1-")?;
        let valid = !components.is_empty()
            && components.split('-').all(|component| {
                !component.is_empty() && component.bytes().all(|byte| byte.is_ascii_digit())
            });
        valid.then(|| sid.to_owned())
    })
}

fn parse_password_hash_section(value: &Value) -> Result<Option<String>, StorageError> {
    match value {
        Value::Null => Ok(None),
        Value::String(value) if value.trim().is_empty() => Ok(None),
        Value::String(value) => Ok(Some(value.trim().to_owned())),
        _ => Err(StorageError::InvalidSecurityData {
            section: "passwordHash".to_owned(),
            reason: "passwordHash must be a string or null".to_owned(),
        }),
    }
}

fn parse_vault_section(value: &Value) -> Result<Option<VaultEnvelope>, StorageError> {
    match value {
        Value::Null => Ok(None),
        Value::Object(_) => {
            let envelope =
                serde_json::from_value::<VaultEnvelope>(value.clone()).map_err(|error| {
                    StorageError::InvalidSecurityData {
                        section: "vault".to_owned(),
                        reason: error.to_string(),
                    }
                })?;
            envelope
                .validate_format()
                .map_err(|error| StorageError::InvalidSecurityData {
                    section: "vault".to_owned(),
                    reason: error.to_string(),
                })?;
            Ok(Some(envelope))
        }
        _ => Err(StorageError::InvalidSecurityData {
            section: "vault".to_owned(),
            reason: "vault must be an object or null".to_owned(),
        }),
    }
}

#[cfg(test)]
mod private_path_tests {
    use super::*;

    #[test]
    fn parses_current_user_sid_from_whoami_csv() {
        let output = "\"WORKSTATION\\alice\",\"S-1-5-21-1234567890-123456789-123456789-1001\"\r\n";
        assert_eq!(
            parse_windows_user_sid(output).as_deref(),
            Some("S-1-5-21-1234567890-123456789-123456789-1001")
        );
        assert!(parse_windows_user_sid("\"WORKSTATION\\alice\",\"not-a-sid\"").is_none());
        assert!(parse_windows_user_sid("").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn restricts_private_files_and_directories() {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir().expect("tempdir");
        let file = temp.path().join("secret");
        fs::write(&file, b"secret").expect("write");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).expect("chmod");
        restrict_private_path(&file, false).expect("restrict file");
        assert_eq!(
            fs::metadata(&file).expect("metadata").permissions().mode() & 0o777,
            0o600
        );

        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755)).expect("chmod");
        restrict_private_path(temp.path(), true).expect("restrict directory");
        assert_eq!(
            fs::metadata(temp.path())
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
}

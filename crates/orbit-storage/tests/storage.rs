use std::fs;
use std::path::{Path, PathBuf};

use orbit_storage::{
    DEFAULT_MAX_LEGACY_BYTES, ImportMode, ImportOptions, STORAGE_SCHEMA_VERSION, Storage,
    restore_backup_to, validate_database,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::tempdir;

const FIXTURE_SHA256: &str = "52119f12692392ee8d43b335c04c88521229b0aaae07eb52378362f05c657ee8";

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/legacy-workspace.json")
}

fn fixture_bytes() -> Vec<u8> {
    fs::read(fixture_path()).expect("fixture should exist")
}

fn minimal_workspace(machine_id: &str, machine_name: &str) -> String {
    json!({
        "schema": 1,
        "groups": [],
        "machines": [{
            "id": machine_id,
            "name": machine_name,
            "ip": "192.0.2.10",
            "port": 22,
            "userName": "ops",
            "authType": "password",
            "authValueEnc": "ZW5jcnlwdGVk"
        }],
        "settings": {
            "autoRefresh": true,
            "autoRefreshConfigured": true
        }
    })
    .to_string()
}

#[test]
fn initializes_database_with_wal_and_versioned_schema() {
    let directory = tempdir().unwrap();
    let database_path = directory.path().join("nested/orbit.db");
    let storage = Storage::open(&database_path).unwrap();

    assert_eq!(storage.journal_mode().unwrap().to_ascii_lowercase(), "wal");
    assert_eq!(storage.source_sha256().unwrap(), None);
    assert_eq!(storage.audit_count().unwrap(), 0);
    storage.check_integrity().unwrap();

    let connection = Connection::open(&database_path).unwrap();
    let user_version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    let migration_version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(user_version, STORAGE_SCHEMA_VERSION);
    assert_eq!(migration_version, STORAGE_SCHEMA_VERSION);
    for table in [
        "schema_migrations",
        "legacy_documents",
        "workspaces",
        "import_audits",
        "machines",
        "settings",
        "workspace_sections",
    ] {
        let exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(exists, 1, "missing table {table}");
    }
}

#[test]
fn imports_legacy_fixture_without_losing_unknown_or_sensitive_fields() {
    let raw = fixture_bytes();
    let mut storage = Storage::open_in_memory().unwrap();
    let report = storage
        .import_legacy_bytes(
            &raw,
            ImportOptions {
                source_path: Some("legacy-workspace.json".to_owned()),
                app_version: Some("1.0.1".to_owned()),
                ..ImportOptions::default()
            },
        )
        .unwrap();

    assert_eq!(report.document_id, FIXTURE_SHA256);
    assert_eq!(report.source_sha256, FIXTURE_SHA256);
    assert_eq!(report.source_schema, Some(1));
    assert_eq!(report.app_version.as_deref(), Some("1.0.1"));
    assert!(!report.already_imported);
    assert_eq!(report.machine_count, 2);
    assert_eq!(report.group_count, 1);
    assert_eq!(report.setting_count, 3);
    assert_eq!(report.section_count, 8);
    assert_eq!(
        report.known_sections,
        [
            "batchTasks",
            "commands",
            "groups",
            "machines",
            "providers",
            "settings",
            "trashPolicy"
        ]
    );
    assert_eq!(report.unknown_sections, ["futureSection"]);
    assert!(report.warnings.is_empty());
    assert!(!serde_json::to_string(&report).unwrap().contains("bm9k"));

    let machines = storage.machine_documents().unwrap();
    assert_eq!(machines.len(), 2);
    let fixture: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(machines[0], fixture["machines"][0]);
    assert_eq!(machines[1], fixture["machines"][1]);
    assert_eq!(
        machines[0]["authValueEnc"],
        "bm9kZS1lbmNyeXB0ZWQtcGFzc3dvcmQ="
    );
    assert_eq!(machines[0]["unknownMachineField"]["keep"], true);

    let settings = storage.settings_snapshot().unwrap();
    assert_eq!(settings["autoRefresh"], json!(true));
    assert_eq!(settings["githubSync"]["provider"], json!("webdav"));
    assert_eq!(
        settings["githubSync"]["tokenEnc"],
        json!("bm9kZS1lbmNyeXB0ZWQtc3luYy10b2tlbg==")
    );
    assert_eq!(
        storage.get_setting("autoRefresh").unwrap(),
        Some(json!(true))
    );

    let sections = storage.sections().unwrap();
    assert_eq!(sections.len(), 8);
    assert!(sections.contains(&("futureSection".to_owned(), "unknown".to_owned())));
    assert_eq!(
        storage.section_payload("futureSection").unwrap(),
        Some(fixture["futureSection"].clone())
    );
    assert_eq!(
        storage.source_sha256().unwrap().as_deref(),
        Some(FIXTURE_SHA256)
    );
    assert_eq!(storage.audit_count().unwrap(), 1);

    assert_eq!(
        storage
            .get_setting("missing")
            .expect("missing setting is not an error"),
        None
    );
}

#[test]
fn normalized_machine_columns_and_raw_document_are_both_preserved() {
    let directory = tempdir().unwrap();
    let database_path = directory.path().join("orbit.db");
    let mut storage = Storage::open(&database_path).unwrap();
    storage
        .import_legacy_file(fixture_path(), ImportOptions::default())
        .unwrap();
    drop(storage);

    let connection = Connection::open(&database_path).unwrap();
    let edge = connection
        .query_row(
            "SELECT host, port, username, auth_type, group_id, is_top, position
             FROM machines WHERE id = 'machine_edge'",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        edge,
        (
            "edge.internal".to_owned(),
            2222,
            "deploy".to_owned(),
            "key".to_owned(),
            String::new(),
            0,
            1
        )
    );
    let raw_document: String = connection
        .query_row(
            "SELECT document_json FROM machines WHERE id = 'machine_edge'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let document: Value = serde_json::from_str(&raw_document).unwrap();
    assert_eq!(document["authValueEnc"], "bm9kZS1lbmNyeXB0ZWQta2V5");
    assert_eq!(document["keyPath"], "~/.ssh/id_ed25519");

    let stored_raw: String = connection
        .query_row(
            "SELECT raw_json FROM legacy_documents WHERE sha256 = ?1",
            [FIXTURE_SHA256],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored_raw.as_bytes(), fixture_bytes());
}

#[test]
fn reimporting_identical_content_is_idempotent_and_audited() {
    let raw = fixture_bytes();
    let mut storage = Storage::open_in_memory().unwrap();
    let first = storage
        .import_legacy_bytes(&raw, ImportOptions::default())
        .unwrap();
    let second = storage
        .import_legacy_bytes(
            &raw,
            ImportOptions {
                source_path: Some("second-copy.json".to_owned()),
                app_version: Some("0.1.0".to_owned()),
                ..ImportOptions::default()
            },
        )
        .unwrap();

    assert!(!first.already_imported);
    assert!(second.already_imported);
    assert_eq!(second.machine_count, first.machine_count);
    assert_eq!(second.setting_count, first.setting_count);
    assert_eq!(second.section_count, first.section_count);
    assert_eq!(second.known_sections, first.known_sections);
    assert_eq!(second.unknown_sections, first.unknown_sections);
    assert_eq!(second.source_path.as_deref(), Some("second-copy.json"));
    assert_eq!(storage.audit_count().unwrap(), 2);
    assert_eq!(
        storage.source_sha256().unwrap().as_deref(),
        Some(FIXTURE_SHA256)
    );
}

#[test]
fn different_content_requires_explicit_replace_and_keeps_history() {
    let mut storage = Storage::open_in_memory().unwrap();
    let first_raw = minimal_workspace("machine_a", "A");
    let second_raw = minimal_workspace("machine_b", "B");
    storage
        .import_legacy_json(&first_raw, ImportOptions::default())
        .unwrap();
    let first_sha = storage.source_sha256().unwrap().unwrap();

    let error = storage
        .import_legacy_json(&second_raw, ImportOptions::default())
        .unwrap_err();
    assert_eq!(error.code(), "WORKSPACE_ALREADY_IMPORTED");
    assert_eq!(
        storage.source_sha256().unwrap().as_deref(),
        Some(first_sha.as_str())
    );
    assert_eq!(storage.machine_documents().unwrap()[0]["id"], "machine_a");

    let replaced = storage
        .import_legacy_json(
            &second_raw,
            ImportOptions {
                mode: ImportMode::Replace,
                source_path: Some("replacement.json".to_owned()),
                ..ImportOptions::default()
            },
        )
        .unwrap();
    assert!(!replaced.already_imported);
    assert_ne!(replaced.source_sha256, first_sha);
    assert_eq!(storage.machine_documents().unwrap()[0]["id"], "machine_b");
    assert_eq!(storage.audit_count().unwrap(), 2);
}

#[test]
fn failed_replace_rolls_back_all_workspace_changes() {
    let directory = tempdir().unwrap();
    let database_path = directory.path().join("orbit.db");
    let mut storage = Storage::open(&database_path).unwrap();
    let original_raw = minimal_workspace("machine_a", "A");
    storage
        .import_legacy_json(&original_raw, ImportOptions::default())
        .unwrap();
    let original_sha = storage.source_sha256().unwrap().unwrap();

    let broken = json!({
        "schema": 1,
        "groups": [],
        "machines": [
            {
                "id": "duplicate",
                "name": "First",
                "ip": "192.0.2.20",
                "port": 22,
                "userName": "ops"
            },
            {
                "id": "duplicate",
                "name": "Second",
                "ip": "192.0.2.21",
                "port": 22,
                "userName": "ops"
            }
        ],
        "settings": {
            "autoRefresh": false
        },
        "futureSection": {
            "shouldNotAppear": true
        }
    })
    .to_string();
    let error = storage
        .import_legacy_json(
            &broken,
            ImportOptions {
                mode: ImportMode::Replace,
                ..ImportOptions::default()
            },
        )
        .unwrap_err();
    assert_eq!(error.code(), "LEGACY_DUPLICATE_MACHINE_ID");

    {
        let connection = Connection::open(&database_path).unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_rollback_machine
                 BEFORE INSERT ON machines
                 WHEN NEW.id = 'rollback_trigger'
                 BEGIN
                     SELECT RAISE(ABORT, 'forced rollback for test');
                 END;",
            )
            .unwrap();
    }
    let mid_transaction_failure = json!({
        "schema": 1,
        "machines": [
            {"id": "new_first", "name": "New first", "port": 22},
            {"id": "rollback_trigger", "name": "Must roll back", "port": 22}
        ],
        "settings": {"autoRefresh": false},
        "futureSection": {"shouldNotAppear": true}
    })
    .to_string();
    let error = storage
        .import_legacy_json(
            &mid_transaction_failure,
            ImportOptions {
                mode: ImportMode::Replace,
                ..ImportOptions::default()
            },
        )
        .unwrap_err();
    assert_eq!(error.code(), "STORAGE_SQLITE");

    assert_eq!(
        storage.source_sha256().unwrap().as_deref(),
        Some(original_sha.as_str())
    );
    assert_eq!(
        storage.machine_documents().unwrap(),
        vec![json!({
            "id": "machine_a",
            "name": "A",
            "ip": "192.0.2.10",
            "port": 22,
            "userName": "ops",
            "authType": "password",
            "authValueEnc": "ZW5jcnlwdGVk"
        })]
    );
    assert_eq!(
        storage.get_setting("autoRefresh").unwrap(),
        Some(json!(true))
    );
    assert_eq!(storage.section_payload("futureSection").unwrap(), None);
    assert_eq!(storage.audit_count().unwrap(), 1);

    let connection = Connection::open(&database_path).unwrap();
    let document_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM legacy_documents", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(document_count, 1);
}

#[test]
fn rejects_malformed_and_oversized_legacy_input() {
    let mut storage = Storage::open_in_memory().unwrap();

    let cases = [
        ("{not-json", "LEGACY_INVALID_JSON"),
        ("[]", "LEGACY_INVALID_ROOT"),
        (
            r#"{"schema":1,"machines":[],"settings":[]}"#,
            "LEGACY_INVALID_SETTINGS",
        ),
        (
            r#"{"schema":1,"machines":{},"settings":{}}"#,
            "LEGACY_INVALID_MACHINES",
        ),
        (
            r#"{"schema":1,"machines":[{"name":"missing id"}]}"#,
            "LEGACY_INVALID_MACHINE",
        ),
        (
            r#"{"schema":1,"machines":[{"id":"bad-port","port":70000}]}"#,
            "LEGACY_INVALID_MACHINE",
        ),
        (
            r#"{"schema":1,"machines":[{"id":"dup"},{"id":"dup"}]}"#,
            "LEGACY_DUPLICATE_MACHINE_ID",
        ),
    ];
    for (raw, expected_code) in cases {
        let error = storage
            .import_legacy_json(raw, ImportOptions::default())
            .unwrap_err();
        assert_eq!(error.code(), expected_code, "input: {raw}");
    }

    let error = storage
        .import_legacy_json(
            r#"{"schema":1,"machines":[],"settings":{}}"#,
            ImportOptions {
                max_bytes: 8,
                ..ImportOptions::default()
            },
        )
        .unwrap_err();
    assert_eq!(error.code(), "LEGACY_TOO_LARGE");
    assert_eq!(DEFAULT_MAX_LEGACY_BYTES, 24 * 1024 * 1024);

    let error = storage
        .import_legacy_bytes(&[0xff, 0xfe], ImportOptions::default())
        .unwrap_err();
    assert_eq!(error.code(), "LEGACY_INVALID_UTF8");

    #[cfg(unix)]
    {
        let directory = tempdir().unwrap();
        let link = directory.path().join("legacy-link.json");
        std::os::unix::fs::symlink(fixture_path(), &link).unwrap();
        let error = storage
            .import_legacy_file(&link, ImportOptions::default())
            .unwrap_err();
        assert_eq!(error.code(), "LEGACY_UNSAFE_SOURCE");
    }

    assert_eq!(storage.source_sha256().unwrap(), None);
    assert_eq!(storage.audit_count().unwrap(), 0);
}

#[test]
fn reports_shape_warnings_but_preserves_known_sections() {
    let mut storage = Storage::open_in_memory().unwrap();
    let raw = r#"{
        "schema": 1,
        "groups": {"unexpected": true},
        "machines": [],
        "settings": {},
        "trashPolicy": [],
        "future": []
    }"#;
    let report = storage
        .import_legacy_json(raw, ImportOptions::default())
        .unwrap();
    assert_eq!(report.warnings.len(), 2);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("groups"))
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("trashPolicy"))
    );
    assert_eq!(
        storage.section_payload("groups").unwrap(),
        Some(json!({"unexpected": true}))
    );
    assert_eq!(
        storage.section_payload("trashPolicy").unwrap(),
        Some(json!([]))
    );
    assert_eq!(report.unknown_sections, ["future"]);
}

#[test]
fn backs_up_validates_and_restores_sqlite_workspace() {
    let directory = tempdir().unwrap();
    let database_path = directory.path().join("data/orbit.db");
    let mut storage = Storage::open(&database_path).unwrap();
    storage
        .import_legacy_bytes(&fixture_bytes(), ImportOptions::default())
        .unwrap();

    let backup_path = directory.path().join("backups/snapshot.orbitdb");
    let backup = storage.backup_to(&backup_path).unwrap();
    assert_eq!(backup.path, backup_path);
    assert!(backup.file_size_bytes > 0);
    assert_eq!(backup.database.schema_version, STORAGE_SCHEMA_VERSION);
    assert!(backup.database.integrity_ok);
    assert_eq!(backup.database.machine_count, 2);
    assert_eq!(backup.database.setting_count, 3);
    assert_eq!(backup.database.section_count, 8);
    assert_eq!(validate_database(&backup_path).unwrap(), backup.database);

    let duplicate = storage.backup_to(&backup_path).unwrap_err();
    assert_eq!(duplicate.code(), "BACKUP_DESTINATION_EXISTS");
    let same_path = storage.backup_to(&database_path).unwrap_err();
    assert_eq!(same_path.code(), "BACKUP_SOURCE_DESTINATION_SAME");

    let restored_path = directory.path().join("restored/orbit.db");
    let restored_info = restore_backup_to(&backup_path, &restored_path).unwrap();
    assert_eq!(restored_info, backup.database);
    let duplicate_restore = restore_backup_to(&backup_path, &restored_path).unwrap_err();
    assert_eq!(duplicate_restore.code(), "BACKUP_DESTINATION_EXISTS");
    let restored = Storage::open(&restored_path).unwrap();
    assert_eq!(restored.machine_documents().unwrap().len(), 2);
    assert_eq!(
        restored.get_setting("autoRefresh").unwrap(),
        Some(json!(true))
    );
    assert_eq!(
        restored.source_sha256().unwrap().as_deref(),
        Some(FIXTURE_SHA256)
    );

    let corrupt_path = directory.path().join("broken.orbitdb");
    fs::write(&corrupt_path, b"not a sqlite database").unwrap();
    let error = validate_database(&corrupt_path).unwrap_err();
    assert_eq!(error.code(), "INVALID_DATABASE");
    let error = restore_backup_to(&corrupt_path, directory.path().join("never.db")).unwrap_err();
    assert_eq!(error.code(), "INVALID_DATABASE");
    assert!(!directory.path().join("never.db").exists());
}

#[test]
fn rejects_database_schema_newer_than_binary() {
    let directory = tempdir().unwrap();
    let database_path = directory.path().join("future.db");
    drop(Storage::open(&database_path).unwrap());
    {
        let connection = Connection::open(&database_path).unwrap();
        connection.pragma_update(None, "user_version", 999).unwrap();
    }
    let error = Storage::open(&database_path).err().unwrap();
    assert_eq!(error.code(), "STORAGE_SCHEMA_TOO_NEW");
}

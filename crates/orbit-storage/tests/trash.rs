use orbit_domain::{
    ErrorCode, MachineId, NoteInput, SecretString, TrashBatchAction, TrashBatchAddRequest,
    TrashBatchDeleteRequest, TrashBatchErrorCode, TrashBatchRestoreRequest, TrashDeletePolicy,
    TrashEntry, TrashId, TrashKind, TrashPolicy, TrashQuery, TrashRestoreConflict,
    TrashRestorePolicy, TrashSort, TrashSourceFilter,
};
use orbit_storage::vault::{DataKey, SecretCodec};
use orbit_storage::{STORAGE_SCHEMA_VERSION, SqliteWorkspace, validate_database};
use rusqlite::Connection;
use tempfile::tempdir;

fn fixed_codec(byte: u8) -> SecretCodec {
    SecretCodec::new(DataKey::from_slice(&[byte; 32]).expect("fixed data key"))
}

fn node(id: &str) -> MachineId {
    MachineId::parse(id).expect("node id")
}

#[allow(clippy::too_many_arguments)]
fn entry(
    id: &str,
    kind: TrashKind,
    original: &str,
    stored: &str,
    size: u64,
    deleted_at: i64,
    expires_at: Option<i64>,
    source: Option<&str>,
    tags: &[&str],
) -> TrashEntry {
    TrashEntry::new(
        TrashId::parse(id).expect("trash id"),
        kind,
        original,
        stored,
        size,
        deleted_at,
        expires_at,
        source.map(node),
        tags,
        "private-remark",
    )
    .expect("trash entry")
}

#[test]
fn batch_add_query_restore_delete_and_partial_failure() {
    let directory = tempdir().expect("tempdir");
    let database = directory.path().join("trash.sqlite3");
    let workspace = SqliteWorkspace::open(&database, fixed_codec(0x51)).expect("open");

    let first = entry(
        "trash-1",
        TrashKind::File,
        "/srv/app/config.yml",
        "files/2027/config.yml",
        100,
        1_000,
        Some(5_000),
        Some("edge-01"),
        &["prod", "config"],
    );
    let second = entry(
        "trash-2",
        TrashKind::Directory,
        "/srv/app/uploads/",
        "folders/uploads",
        5_000,
        2_000,
        None,
        None,
        &["uploads"],
    );
    let third = entry(
        "trash-3",
        TrashKind::Note,
        "~/notes/db.md",
        "notes/db.md",
        40,
        3_000,
        Some(3_500),
        Some("edge-02"),
        &["db", "prod"],
    );
    let mut invalid = first.clone();
    invalid.id = TrashId::parse("trash-invalid").expect("id");
    invalid.stored_relative_path = "../escape".to_owned();

    let added = workspace
        .add_trash_entries(TrashBatchAddRequest {
            entries: vec![
                first.clone(),
                second.clone(),
                invalid,
                third.clone(),
                first.clone(),
            ],
        })
        .expect("batch add");
    assert_eq!(added.requested, 5);
    assert_eq!(added.succeeded.len(), 3);
    assert_eq!(added.failed.len(), 2);
    assert!(added.failed.iter().any(|failure| {
        failure.code == TrashBatchErrorCode::PathTraversal && failure.id.is_some()
    }));
    assert!(
        added
            .failed
            .iter()
            .any(|failure| failure.code == TrashBatchErrorCode::Duplicate)
    );
    let stored_second = workspace
        .get_trash_entry(&second.id)
        .expect("query")
        .expect("second");
    assert_eq!(
        stored_second.expires_at,
        Some(2_000 + 30 * 86_400_000),
        "policy retention must fill missing expiry"
    );
    assert_eq!(stored_second.original_path, "/srv/app/uploads");

    let newest = workspace.list_trash(&TrashQuery::default()).expect("list");
    assert_eq!(
        newest
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>(),
        vec![third.id.clone(), second.id.clone(), first.id.clone()]
    );

    let mut query = TrashQuery {
        kinds: vec![TrashKind::File, TrashKind::Directory],
        ..TrashQuery::default()
    };
    assert_eq!(workspace.list_trash(&query).expect("kind").len(), 2);
    query = TrashQuery {
        source: TrashSourceFilter::Node(node("edge-01")),
        ..TrashQuery::default()
    };
    assert_eq!(workspace.list_trash(&query).expect("node").len(), 1);
    query = TrashQuery {
        source: TrashSourceFilter::LocalOnly,
        ..TrashQuery::default()
    };
    assert_eq!(workspace.list_trash(&query).expect("local").len(), 1);
    query = TrashQuery {
        deleted_from: Some(1_500),
        deleted_to: Some(2_500),
        ..TrashQuery::default()
    };
    let ranged = workspace.list_trash(&query).expect("date range");
    assert_eq!(ranged[0].id, second.id);
    query = TrashQuery {
        expires_before: Some(4_000),
        sort: TrashSort::ExpiringSoonest,
        ..TrashQuery::default()
    };
    let expiring = workspace.list_trash(&query).expect("expiry");
    assert_eq!(
        expiring
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>(),
        vec![third.id.clone()]
    );
    query = TrashQuery {
        tags: vec![" PROD ".to_owned()],
        ..TrashQuery::default()
    };
    let tagged = workspace.list_trash(&query).expect("tag");
    assert_eq!(tagged.len(), 2);
    query = TrashQuery {
        search: Some("uploads".to_owned()),
        ..TrashQuery::default()
    };
    assert_eq!(
        workspace.list_trash(&query).expect("search path")[0].id,
        second.id
    );
    query = TrashQuery {
        search: Some("edge-02 db".to_owned()),
        ..TrashQuery::default()
    };
    assert_eq!(
        workspace.list_trash(&query).expect("search metadata")[0].id,
        third.id
    );
    query = TrashQuery {
        sort: TrashSort::Largest,
        ..TrashQuery::default()
    };
    assert_eq!(
        workspace.list_trash(&query).expect("largest")[0].id,
        second.id
    );
    query = TrashQuery {
        sort: TrashSort::Smallest,
        ..TrashQuery::default()
    };
    assert_eq!(
        workspace.list_trash(&query).expect("smallest")[0].id,
        third.id
    );
    query = TrashQuery {
        offset: 1,
        limit: Some(1),
        ..TrashQuery::default()
    };
    assert_eq!(
        workspace.list_trash(&query).expect("paged")[0].id,
        second.id
    );

    let missing = TrashId::parse("trash-missing").expect("id");
    let restored = workspace
        .restore_trash_entries(TrashBatchRestoreRequest {
            ids: vec![
                first.id.clone(),
                third.id.clone(),
                missing.clone(),
                first.id.clone(),
            ],
            policy: TrashRestorePolicy {
                conflict: TrashRestoreConflict::Fail,
            },
            occupied_paths: vec!["/srv/app/config.yml".to_owned()],
        })
        .expect("restore");
    assert_eq!(restored.requested, 4);
    assert_eq!(restored.succeeded.len(), 1);
    assert_eq!(restored.succeeded[0].id, third.id);
    assert_eq!(
        restored.succeeded[0].destination_path.as_deref(),
        Some("~/notes/db.md")
    );
    assert!(
        restored
            .failed
            .iter()
            .any(|failure| failure.code == TrashBatchErrorCode::Conflict)
    );
    assert!(
        restored
            .failed
            .iter()
            .any(|failure| failure.code == TrashBatchErrorCode::NotFound)
    );
    assert!(
        workspace
            .get_trash_entry(&first.id)
            .expect("entry")
            .is_some()
    );
    assert!(
        workspace
            .get_trash_entry(&third.id)
            .expect("entry")
            .is_none()
    );

    let renamed = workspace
        .restore_trash_entries(TrashBatchRestoreRequest {
            ids: vec![first.id.clone()],
            policy: TrashRestorePolicy {
                conflict: TrashRestoreConflict::Rename,
            },
            occupied_paths: vec![
                "/srv/app/config.yml".to_owned(),
                "/srv/app/config (restored).yml".to_owned(),
            ],
        })
        .expect("rename restore");
    assert!(renamed.is_complete_success());
    assert_eq!(
        renamed.succeeded[0].destination_path.as_deref(),
        Some("/srv/app/config (restored 2).yml")
    );

    let expired = entry(
        "trash-expired",
        TrashKind::File,
        "/srv/expired.log",
        "files/expired.log",
        10,
        4_000,
        Some(4_500),
        None,
        &[],
    );
    let active = entry(
        "trash-active",
        TrashKind::File,
        "/srv/active.log",
        "files/active.log",
        20,
        4_100,
        Some(9_000),
        None,
        &[],
    );
    workspace
        .add_trash_entries(TrashBatchAddRequest {
            entries: vec![expired.clone(), active.clone()],
        })
        .expect("add delete fixtures");
    let deleted = workspace
        .delete_trash_entries(TrashBatchDeleteRequest {
            ids: vec![expired.id.clone(), active.id.clone(), missing.clone()],
            policy: TrashDeletePolicy::ExpiredOnly { now: 5_000 },
        })
        .expect("delete expired only");
    assert_eq!(deleted.succeeded.len(), 1);
    assert_eq!(deleted.succeeded[0].action, TrashBatchAction::Purged);
    assert_eq!(deleted.succeeded[0].id, expired.id);
    assert!(
        deleted
            .failed
            .iter()
            .any(|failure| failure.code == TrashBatchErrorCode::NotExpired)
    );
    assert!(
        workspace
            .get_trash_entry(&active.id)
            .expect("entry")
            .is_some()
    );
    let immediate = workspace
        .delete_trash_entries(TrashBatchDeleteRequest {
            ids: vec![active.id.clone(), second.id.clone()],
            policy: TrashDeletePolicy::Immediate,
        })
        .expect("immediate delete");
    assert!(immediate.is_complete_success());

    workspace.lock_session().expect("lock");
    assert_eq!(
        workspace
            .list_trash(&TrashQuery::default())
            .expect_err("locked list")
            .code,
        ErrorCode::WorkspaceLocked
    );
    assert_eq!(
        workspace.trash_policy().expect_err("locked policy").code,
        ErrorCode::WorkspaceLocked
    );
}

#[test]
fn policy_cleanup_enforces_retention_and_capacity_and_persists() {
    let directory = tempdir().expect("tempdir");
    let database = directory.path().join("policy.sqlite3");
    {
        let workspace = SqliteWorkspace::open(&database, fixed_codec(0x52)).expect("open");
        let saved = workspace
            .save_trash_policy(
                TrashPolicy {
                    retention_days: 7,
                    max_total_bytes: Some(600),
                    max_entries: Some(3),
                    auto_purge_expired: true,
                    updated_at: 0,
                },
                100,
            )
            .expect("save policy");
        assert_eq!(saved.updated_at, 100);
        assert_eq!(workspace.trash_policy().expect("policy"), saved);

        let expired = entry(
            "trash-a",
            TrashKind::File,
            "/srv/a",
            "files/a",
            200,
            1_000,
            Some(1_001),
            None,
            &[],
        );
        let oldest = entry(
            "trash-b",
            TrashKind::File,
            "/srv/b",
            "files/b",
            300,
            2_000,
            None,
            None,
            &[],
        );
        let middle = entry(
            "trash-c",
            TrashKind::File,
            "/srv/c",
            "files/c",
            250,
            3_000,
            None,
            None,
            &[],
        );
        let newest = entry(
            "trash-d",
            TrashKind::File,
            "/srv/d",
            "files/d",
            200,
            4_000,
            None,
            None,
            &[],
        );
        workspace
            .add_trash_entries(TrashBatchAddRequest {
                entries: vec![expired, oldest, middle, newest],
            })
            .expect("add entries");
        let enforced = workspace.enforce_trash_policy(2_000).expect("enforce");
        assert_eq!(
            enforced
                .succeeded
                .iter()
                .map(|success| (success.id.as_str(), success.action))
                .collect::<Vec<_>>(),
            vec![
                ("trash-a", TrashBatchAction::Expired),
                ("trash-b", TrashBatchAction::Evicted),
            ]
        );
        let remaining = workspace
            .list_trash(&TrashQuery::default())
            .expect("remaining");
        assert_eq!(
            remaining
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["trash-d", "trash-c"]
        );
        assert_eq!(
            remaining
                .iter()
                .find(|entry| entry.id.as_str() == "trash-d")
                .expect("newest")
                .expires_at,
            Some(4_000 + 7 * 86_400_000)
        );
        workspace
            .save_trash_policy(
                TrashPolicy {
                    retention_days: 7,
                    max_total_bytes: None,
                    max_entries: Some(1),
                    auto_purge_expired: true,
                    updated_at: 0,
                },
                200,
            )
            .expect("tighten policy");
        let enforced = workspace
            .enforce_trash_policy(2_001)
            .expect("enforce count");
        assert_eq!(enforced.succeeded.len(), 1);
        assert_eq!(enforced.succeeded[0].id.as_str(), "trash-c");
        assert_eq!(enforced.succeeded[0].action, TrashBatchAction::Evicted);
    }

    let reopened = SqliteWorkspace::open(&database, fixed_codec(0x52)).expect("reopen");
    assert_eq!(
        reopened.trash_policy().expect("policy").max_entries,
        Some(1)
    );
    assert_eq!(
        reopened
            .list_trash(&TrashQuery::default())
            .expect("reopened")
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        vec!["trash-d"]
    );
    let explicit = entry(
        "trash-expired-disabled",
        TrashKind::File,
        "/srv/e",
        "files/e",
        1,
        2_100,
        Some(2_101),
        None,
        &[],
    );
    reopened
        .add_trash_entries(TrashBatchAddRequest {
            entries: vec![explicit],
        })
        .expect("add disabled expiry");
    reopened
        .save_trash_policy(
            TrashPolicy {
                retention_days: 7,
                max_total_bytes: None,
                max_entries: Some(10),
                auto_purge_expired: false,
                updated_at: 0,
            },
            2_102,
        )
        .expect("disable auto purge");
    assert!(
        reopened
            .enforce_trash_policy(3_000)
            .expect("enforce disabled")
            .succeeded
            .is_empty()
    );
    let cleaned = reopened.cleanup_expired_trash(3_000).expect("cleanup");
    assert_eq!(cleaned.succeeded.len(), 1);
    assert_eq!(cleaned.succeeded[0].action, TrashBatchAction::Expired);
}

#[test]
fn database_error_rolls_back_whole_add_batch() {
    let directory = tempdir().expect("tempdir");
    let database = directory.path().join("rollback.sqlite3");
    let workspace = SqliteWorkspace::open(&database, fixed_codec(0x53)).expect("open");
    {
        let connection = Connection::open(&database).expect("raw sqlite");
        connection
            .execute_batch(
                "CREATE TRIGGER fail_trash_insert
                 BEFORE INSERT ON trash_entries
                 WHEN NEW.id = 'trash-fail'
                 BEGIN
                   SELECT RAISE(ABORT, 'forced note failure');
                 END;",
            )
            .expect("trigger");
    }
    let first = entry(
        "trash-ok",
        TrashKind::File,
        "/srv/ok",
        "files/ok",
        1,
        10,
        None,
        None,
        &[],
    );
    let second = entry(
        "trash-fail",
        TrashKind::File,
        "/srv/fail",
        "files/fail",
        1,
        11,
        None,
        None,
        &[],
    );
    let error = workspace
        .add_trash_entries(TrashBatchAddRequest {
            entries: vec![first, second],
        })
        .expect_err("forced failure");
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(!error.message.contains("/srv/"));
    assert!(
        workspace
            .get_trash_entry(&TrashId::parse("trash-ok").expect("id"))
            .expect("query")
            .is_none()
    );
}

fn downgrade_database(database: &std::path::Path, version: i64) {
    let connection = Connection::open(database).expect("raw sqlite");
    let mut sql = String::from(
        "DROP TABLE trash_policies;
         DROP TABLE trash_entries;",
    );
    if version < 3 {
        sql.push_str(" DROP TABLE note_tags;");
    }
    if version < 2 {
        sql.push_str(" DROP TABLE notes; DROP TABLE note_folders;");
    }
    sql.push_str(&format!(
        " DELETE FROM schema_migrations WHERE version > {version};
          UPDATE workspaces SET schema_version = {version} WHERE id = 'default';
          PRAGMA user_version = {version};"
    ));
    connection.execute_batch(&sql).expect("downgrade schema");
}

#[test]
fn migrates_schema_versions_one_two_and_three_to_v4() {
    for version in [1_i64, 2, 3] {
        let directory = tempdir().expect("tempdir");
        let database = directory.path().join(format!("v{version}.sqlite3"));
        drop(SqliteWorkspace::open(&database, fixed_codec(0x54)).expect("current schema"));
        downgrade_database(&database, version);
        let validated = validate_database(&database).expect("validate older schema");
        assert_eq!(validated.schema_version, version);

        let workspace = SqliteWorkspace::open(&database, fixed_codec(0x54)).expect("migrate");
        assert_eq!(workspace.trash_policy().expect("policy").retention_days, 30);
        workspace
            .create_note(
                NoteInput {
                    body: SecretString::from("# migration note"),
                    ..NoteInput::default()
                },
                1,
            )
            .expect("notes remain usable");
        let added = workspace
            .add_trash_entries(TrashBatchAddRequest {
                entries: vec![entry(
                    "trash-migrated",
                    TrashKind::File,
                    "/srv/migrated",
                    "files/migrated",
                    12,
                    10,
                    None,
                    None,
                    &[],
                )],
            })
            .expect("trash usable");
        assert!(added.is_complete_success());
        drop(workspace);

        let connection = Connection::open(&database).expect("raw sqlite");
        let user_version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(user_version, STORAGE_SCHEMA_VERSION);
        let migrations = connection
            .prepare("SELECT version FROM schema_migrations ORDER BY version")
            .expect("migrations")
            .query_map([], |row| row.get::<_, i64>(0))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect");
        assert_eq!(migrations, vec![1, 2, 3, 4], "from schema v{version}");
        for table in [
            "note_folders",
            "notes",
            "note_tags",
            "trash_entries",
            "trash_policies",
        ] {
            let exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get(0),
                )
                .expect("table");
            assert_eq!(exists, 1, "missing {table} from v{version}");
        }
    }
}

#[test]
fn debug_and_batch_errors_redact_trash_paths_and_tags() {
    let directory = tempdir().expect("tempdir");
    let database = directory.path().join("redaction.sqlite3");
    {
        let workspace = SqliteWorkspace::open(&database, fixed_codec(0x55)).expect("open");
        workspace
            .add_trash_entries(TrashBatchAddRequest {
                entries: vec![entry(
                    "trash-redacted",
                    TrashKind::File,
                    "/srv/app/top-secret-name.txt",
                    "files/top-secret-stored.txt",
                    5,
                    10,
                    None,
                    Some("edge-01"),
                    &["secret-tag"],
                )],
            })
            .expect("add");
    }
    let workspace = SqliteWorkspace::open(&database, fixed_codec(0x55)).expect("reopen");
    let entry = workspace
        .get_trash_entry(&TrashId::parse("trash-redacted").expect("id"))
        .expect("entry")
        .expect("stored");
    let debug = format!("{entry:?}");
    let result = workspace
        .restore_trash_entries(TrashBatchRestoreRequest {
            ids: vec![TrashId::parse("trash-redacted").expect("id")],
            policy: TrashRestorePolicy::default(),
            occupied_paths: vec!["/srv/app/top-secret-name.txt".to_owned()],
        })
        .expect("conflicting restore");
    let result_debug = format!("{result:?}");
    let error = result.failed[0].message.clone();
    for sensitive in [
        "top-secret-name.txt",
        "top-secret-stored.txt",
        "secret-tag",
        "private-remark",
    ] {
        assert!(!debug.contains(sensitive));
        assert!(!error.contains(sensitive));
        assert!(!result_debug.contains(sensitive));
    }
}

use std::fs;
use std::path::Path;

use orbit_domain::{ErrorCode, NoteInput, NoteQuery, NoteSort, NoteUpdate, SecretString};
use orbit_storage::vault::{DataKey, SecretCodec};
use orbit_storage::{STORAGE_SCHEMA_VERSION, SqliteWorkspace, validate_database};
use rusqlite::Connection;
use tempfile::tempdir;

fn fixed_codec(byte: u8) -> SecretCodec {
    SecretCodec::new(DataKey::from_slice(&[byte; 32]).expect("fixed data key"))
}

fn assert_files_do_not_contain(root: &Path, forbidden: &[&str]) {
    for entry in fs::read_dir(root).expect("read temp directory") {
        let path = entry.expect("directory entry").path();
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).expect("read database artifact");
        for needle in forbidden {
            assert!(
                !bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_bytes()),
                "plaintext note content found in {}",
                path.display()
            );
        }
    }
}

#[test]
fn notes_roundtrip_encrypt_search_sort_and_folder_crud() {
    let directory = tempdir().expect("tempdir");
    let database = directory.path().join("orbit.sqlite3");
    let body_one = "# 数据库巡检\n\n检查 **复制延迟** 与 [手册](https://example.com)。\n\n```\nUNIQUE_BODY_ONE_7f4b\n```";
    let body_two = "# 网络排障\n\n确认防火墙和路由。\n\n```\nUNIQUE_BODY_TWO_9a2c\n```";

    let (folder_id, note_one_id) = {
        let workspace =
            SqliteWorkspace::open(&database, fixed_codec(0x4d)).expect("open workspace");
        let root = workspace
            .create_note_folder("Runbooks", None, 0, 100)
            .expect("root folder");
        let child = workspace
            .create_note_folder("Linux", Some(root.id.clone()), 0, 101)
            .expect("child folder");
        assert_eq!(
            workspace
                .create_note_folder("runbooks", None, 1, 102)
                .expect_err("duplicate folder")
                .code,
            ErrorCode::Conflict
        );
        assert!(
            workspace
                .update_note_folder(&root.id, None, Some(Some(child.id.clone())), None, 103,)
                .expect_err("cycle")
                .message
                .contains("循环")
        );
        let updated_child = workspace
            .update_note_folder(
                &child.id,
                Some("Linux Ops"),
                Some(Some(root.id.clone())),
                Some(2),
                104,
            )
            .expect("rename folder");
        assert_eq!(updated_child.name, "Linux Ops");
        assert_eq!(updated_child.position, 2);
        assert_eq!(workspace.list_note_folders().expect("folders").len(), 2);

        let first = workspace
            .create_note(
                NoteInput {
                    body: SecretString::from(body_one),
                    folder_id: Some(child.id.clone()),
                    host_id: "edge-01".to_owned(),
                    local_path: "~/notes/db.md".to_owned(),
                    tags: vec!["prod".to_owned(), "db".to_owned()],
                    is_favorite: true,
                    ..NoteInput::default()
                },
                200,
            )
            .expect("first note");
        assert_eq!(first.title, "数据库巡检");
        assert_eq!(first.tags, vec!["prod".to_owned(), "db".to_owned()]);
        let third = workspace
            .create_note(
                NoteInput {
                    body: SecretString::from(body_two),
                    host_id: "edge-02".to_owned(),
                    tags: vec!["prod".to_owned(), "net".to_owned()],
                    is_pinned: true,
                    ..NoteInput::default()
                },
                201,
            )
            .expect("second note");
        workspace
            .create_note(
                NoteInput {
                    body: SecretString::from("# 私人备忘\n\n仅保存在本地。"),
                    tags: vec!["personal".to_owned()],
                    ..NoteInput::default()
                },
                202,
            )
            .expect("third note");

        let by_host = workspace
            .list_notes(&NoteQuery {
                host_id: Some("edge-01".to_owned()),
                ..NoteQuery::default()
            })
            .expect("host query");
        assert_eq!(by_host.len(), 1);
        assert_eq!(by_host[0].id, first.id);

        let by_folder = workspace
            .list_notes(&NoteQuery {
                folder_id: Some(child.id.clone()),
                ..NoteQuery::default()
            })
            .expect("folder query");
        assert_eq!(by_folder.len(), 1);
        assert_eq!(by_folder[0].id, first.id);

        let by_tag = workspace
            .list_notes(&NoteQuery {
                tag: Some(" PROD ".to_owned()),
                ..NoteQuery::default()
            })
            .expect("tag query");
        assert_eq!(by_tag.len(), 2);
        assert!(
            by_tag
                .iter()
                .all(|note| note.tags.contains(&"prod".to_owned()))
        );

        let favorites = workspace
            .list_notes(&NoteQuery {
                favorites_only: true,
                ..NoteQuery::default()
            })
            .expect("favorite query");
        assert_eq!(favorites.len(), 1);
        assert_eq!(favorites[0].id, first.id);

        let body_search = workspace
            .list_notes(&NoteQuery {
                search: Some("UNIQUE_BODY_ONE_7f4b".to_owned()),
                ..NoteQuery::default()
            })
            .expect("body search");
        assert_eq!(body_search.len(), 1);
        assert_eq!(body_search[0].id, first.id);

        let metadata_search = workspace
            .list_notes(&NoteQuery {
                search: Some("防火墙 edge-02".to_owned()),
                ..NoteQuery::default()
            })
            .expect("metadata search");
        assert_eq!(metadata_search.len(), 1);
        assert_eq!(metadata_search[0].host_id, "edge-02");

        workspace
            .mark_note_viewed(&first.id, 300)
            .expect("mark viewed");
        let recent = workspace
            .list_notes(&NoteQuery {
                pinned_first: false,
                sort: NoteSort::Recent,
                ..NoteQuery::default()
            })
            .expect("recent notes");
        assert_eq!(recent[0].id, first.id);
        assert_eq!(recent[0].last_viewed_at, Some(300));

        let paged = workspace
            .list_notes(&NoteQuery {
                offset: 1,
                limit: Some(1),
                ..NoteQuery::default()
            })
            .expect("paged notes");
        assert_eq!(paged.len(), 1);

        let updated = workspace
            .update_note(
                &first.id,
                NoteUpdate {
                    title: Some("更新后的巡检".to_owned()),
                    body: Some(SecretString::from(
                        "# 更新后的巡检\n\n正文\n\n```\nUPDATED_BODY_ONLY_55e1\n```",
                    )),
                    tags: Some(vec!["critical".to_owned()]),
                    is_pinned: Some(true),
                    is_favorite: Some(false),
                    ..NoteUpdate::default()
                },
                400,
            )
            .expect("update note");
        assert_eq!(updated.title, "更新后的巡检");
        assert_eq!(updated.summary, "更新后的巡检 正文");
        assert_eq!(updated.tags, vec!["critical".to_owned()]);
        assert!(updated.is_pinned);
        assert!(!updated.is_favorite);
        assert!(workspace.delete_note(&third.id).expect("delete note"));
        assert!(
            workspace
                .get_note(&third.id)
                .expect("deleted note")
                .is_none()
        );

        let root_delete = workspace
            .delete_note_folder(&root.id, 500)
            .expect("delete tree");
        assert!(root_delete);
        assert!(
            workspace
                .get_note_folder(&child.id)
                .expect("child")
                .is_none()
        );
        let orphaned = workspace
            .get_note(&first.id)
            .expect("note")
            .expect("exists");
        assert!(orphaned.folder_id.is_none());

        workspace.lock_session().expect("lock");
        assert_eq!(
            workspace
                .list_notes(&NoteQuery::default())
                .expect_err("locked")
                .code,
            ErrorCode::WorkspaceLocked
        );
        assert_eq!(
            workspace
                .create_note(NoteInput::default(), 600)
                .expect_err("locked")
                .code,
            ErrorCode::WorkspaceLocked
        );

        (root.id, first.id)
    };

    assert_files_do_not_contain(
        directory.path(),
        &[
            "UNIQUE_BODY_ONE_7f4b",
            "UNIQUE_BODY_TWO_9a2c",
            "UPDATED_BODY_ONLY_55e1",
            "4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d",
        ],
    );

    let reopened =
        SqliteWorkspace::open(&database, fixed_codec(0x4d)).expect("reopen encrypted notes");
    reopened.unlock_session().expect("unlock");
    let stored = reopened
        .get_note(&note_one_id)
        .expect("read note")
        .expect("stored note");
    assert!(stored.body.expose().contains("UPDATED_BODY_ONLY_55e1"));
    assert!(
        reopened
            .get_note_folder(&folder_id)
            .expect("folder")
            .is_none()
    );
}

#[test]
fn migrates_v1_database_to_v4_and_preserves_existing_tables() {
    let directory = tempdir().expect("tempdir");
    let database = directory.path().join("legacy.sqlite3");
    drop(SqliteWorkspace::open(&database, fixed_codec(0x22)).expect("open current schema"));
    {
        let connection = Connection::open(&database).expect("raw sqlite");
        connection
            .execute_batch(
                "DROP TABLE trash_policies;
                 DROP TABLE trash_entries;
                 DROP TABLE note_tags;
                 DROP TABLE notes;
                 DROP TABLE note_folders;
                 DELETE FROM schema_migrations WHERE version >= 2;
                 UPDATE workspaces SET schema_version = 1 WHERE id = 'default';
                 PRAGMA user_version = 1;",
            )
            .expect("downgrade to v1");
    }
    let validated = validate_database(&database).expect("validate older backup");
    assert_eq!(validated.schema_version, 1);

    let workspace = SqliteWorkspace::open(&database, fixed_codec(0x22)).expect("migrate");
    let note = workspace
        .create_note(
            NoteInput {
                body: SecretString::from("# 迁移后笔记\n\n正文"),
                ..NoteInput::default()
            },
            10,
        )
        .expect("create migrated note");
    assert_eq!(note.title, "迁移后笔记");
    drop(workspace);

    let connection = Connection::open(&database).expect("raw sqlite");
    let user_version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(user_version, STORAGE_SCHEMA_VERSION);
    let migrations = connection
        .prepare("SELECT version FROM schema_migrations ORDER BY version")
        .expect("prepare migrations")
        .query_map([], |row| row.get::<_, i64>(0))
        .expect("query migrations")
        .collect::<Result<Vec<_>, _>>()
        .expect("migrations");
    assert_eq!(migrations, vec![1, 2, 3, 4]);
    for table in [
        "machines",
        "settings",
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
            .expect("table lookup");
        assert_eq!(exists, 1, "missing table {table}");
    }
}

#[test]
fn tampered_note_ciphertext_fails_closed_without_leaking_content() {
    let directory = tempdir().expect("tempdir");
    let database = directory.path().join("tampered.sqlite3");
    let id = {
        let workspace = SqliteWorkspace::open(&database, fixed_codec(0x66)).expect("open");
        let note = workspace
            .create_note(
                NoteInput {
                    body: SecretString::from("TAMPER_SECRET_BODY_9988"),
                    ..NoteInput::default()
                },
                1,
            )
            .expect("note");
        note.id
    };
    let ciphertext = {
        let connection = Connection::open(&database).expect("raw sqlite");
        let encrypted: String = connection
            .query_row(
                "SELECT body_encrypted FROM notes WHERE id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )
            .expect("ciphertext");
        let mut mutated = encrypted.into_bytes();
        let last = mutated.len() - 2;
        mutated[last] = if mutated[last] == b'A' { b'B' } else { b'A' };
        let tampered = String::from_utf8(mutated).expect("base64");
        connection
            .execute(
                "UPDATE notes SET body_encrypted = ?2 WHERE id = ?1",
                rusqlite::params![id.as_str(), &tampered],
            )
            .expect("tamper");
        tampered
    };

    let workspace = SqliteWorkspace::open(&database, fixed_codec(0x66)).expect("reopen");
    let error = workspace.get_note(&id).expect_err("tampered ciphertext");
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(error.message.starts_with("NOTE_ENCRYPTION:"));
    assert!(!error.message.contains("TAMPER_SECRET_BODY_9988"));
    assert!(!error.message.contains(&ciphertext));
}

#[test]
fn folder_rename_conflict_rolls_back_and_delete_summary_unfiles_only_subtree() {
    let directory = tempdir().expect("tempdir");
    let database = directory.path().join("folders.sqlite3");
    let workspace = SqliteWorkspace::open(&database, fixed_codec(0x73)).expect("open workspace");
    let root = workspace
        .create_note_folder("Runbooks", None, 0, 10)
        .expect("root");
    let child = workspace
        .create_note_folder("Linux", Some(root.id.clone()), 0, 11)
        .expect("child");
    let sibling = workspace
        .create_note_folder("Windows", Some(root.id.clone()), 1, 12)
        .expect("sibling");
    let keep = workspace
        .create_note_folder("Personal", None, 1, 13)
        .expect("keep");
    let nested_note = workspace
        .create_note(
            NoteInput {
                title: "Nested".to_owned(),
                body: SecretString::from("nested body"),
                folder_id: Some(child.id.clone()),
                ..NoteInput::default()
            },
            20,
        )
        .expect("nested note");
    let root_note = workspace
        .create_note(
            NoteInput {
                title: "Root".to_owned(),
                body: SecretString::from("root body"),
                folder_id: Some(root.id.clone()),
                ..NoteInput::default()
            },
            21,
        )
        .expect("root note");
    let kept_note = workspace
        .create_note(
            NoteInput {
                title: "Kept".to_owned(),
                body: SecretString::from("kept body"),
                folder_id: Some(keep.id.clone()),
                ..NoteInput::default()
            },
            22,
        )
        .expect("kept note");

    let error = workspace
        .update_note_folder(&sibling.id, Some(" linux "), None, Some(7), 30)
        .expect_err("duplicate rename");
    assert_eq!(error.code, ErrorCode::Conflict);
    let unchanged = workspace
        .get_note_folder(&sibling.id)
        .expect("sibling lookup")
        .expect("sibling");
    assert_eq!(unchanged.name, "Windows");
    assert_eq!(unchanged.position, 1);
    assert_eq!(unchanged.updated_at, 12);
    assert_eq!(
        workspace
            .delete_note_folder_with_summary(&root.id, 0)
            .expect_err("invalid delete timestamp")
            .code,
        ErrorCode::InvalidArgument
    );

    let summary = workspace
        .delete_note_folder_with_summary(&root.id, 40)
        .expect("delete subtree");
    assert_eq!(summary.deleted_folders, 3);
    assert_eq!(summary.unfiled_notes, 2);
    assert!(
        workspace
            .list_note_folders()
            .expect("remaining folders")
            .iter()
            .all(|folder| folder.id == keep.id)
    );
    let nested = workspace
        .get_note(&nested_note.id)
        .expect("nested lookup")
        .expect("nested note");
    let root_note = workspace
        .get_note(&root_note.id)
        .expect("root lookup")
        .expect("root note");
    let kept_note = workspace
        .get_note(&kept_note.id)
        .expect("kept lookup")
        .expect("kept note");
    assert!(nested.folder_id.is_none());
    assert!(root_note.folder_id.is_none());
    assert_eq!(nested.updated_at, 40);
    assert_eq!(root_note.updated_at, 40);
    assert_eq!(kept_note.folder_id.as_ref(), Some(&keep.id));
    assert_eq!(kept_note.updated_at, 22);
    assert!(
        !workspace
            .delete_note_folder(&root.id, 41)
            .expect("missing folder delete")
    );
}

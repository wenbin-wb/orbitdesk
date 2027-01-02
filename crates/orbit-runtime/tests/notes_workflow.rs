use std::fs;
use std::path::Path;

use orbit_domain::note::NoteDraft;
use orbit_domain::{NoteFolderId, NoteInput, NoteQuery, SecretString};
use orbit_runtime::{NativeRuntime, RuntimeError, RuntimePaths};
use tempfile::tempdir;

fn open_runtime(root: &Path) -> NativeRuntime {
    NativeRuntime::open(RuntimePaths::for_data_dir(root.join("data"))).expect("runtime")
}

#[test]
fn exports_markdown_and_json_without_overwrite_and_imports_markdown() {
    let directory = tempdir().expect("tempdir");
    let runtime = open_runtime(directory.path());
    let root = runtime
        .create_note_folder_blocking("Runbooks", None, 0)
        .expect("root folder");
    let child = runtime
        .create_note_folder_blocking("Linux", Some(root.id.clone()), 0)
        .expect("child folder");
    let first = runtime
        .create_note_blocking(NoteInput {
            title: "数据库巡检".to_owned(),
            body: SecretString::from("# 数据库巡检\n\n检查 `replication_lag`。"),
            folder_id: Some(child.id.clone()),
            host_id: "edge-01".to_owned(),
            local_path: "~/notes/database.md".to_owned(),
            tags: vec!["prod".to_owned(), "db".to_owned()],
            ..NoteInput::default()
        })
        .expect("first note");
    runtime
        .create_note_blocking(NoteInput {
            title: "网络排障".to_owned(),
            body: SecretString::from("# 网络排障\n\n检查 DNS。"),
            folder_id: Some(root.id.clone()),
            host_id: "edge-02".to_owned(),
            tags: vec!["oncall".to_owned()],
            ..NoteInput::default()
        })
        .expect("second note");

    let markdown_path = directory.path().join("selected.md");
    runtime
        .export_notes_markdown_blocking(Some(std::slice::from_ref(&first.id)), &markdown_path)
        .expect("export selected markdown");
    let markdown = fs::read_to_string(&markdown_path).expect("markdown export");
    assert!(markdown.contains("title: \"数据库巡检\""));
    assert!(markdown.contains("folder: \"Runbooks / Linux\""));
    assert!(markdown.contains("host_id: \"edge-01\""));
    assert!(markdown.contains("local_path: \"~/notes/database.md\""));
    assert!(markdown.contains("不包含密码、密钥、令牌"));
    assert!(!markdown.contains("网络排障"));

    let overwrite = runtime
        .export_notes_markdown_blocking(None, &markdown_path)
        .expect_err("refuse overwrite");
    assert!(overwrite.to_string().contains("拒绝覆盖"));
    assert_eq!(
        fs::read_to_string(&markdown_path).expect("unchanged export"),
        markdown
    );

    let json_path = directory.path().join("all.json");
    runtime
        .export_notes_json_blocking(None, &json_path)
        .expect("export all json");
    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json_path).expect("json export"))
            .expect("valid exported JSON");
    assert_eq!(json["format"], "orbitdesk.notes.export");
    assert_eq!(json["secrets_included"], false);
    assert_eq!(json["notes"].as_array().expect("notes").len(), 2);
    let exported_first = json["notes"]
        .as_array()
        .expect("notes")
        .iter()
        .find(|note| note["id"] == first.id.as_str())
        .expect("selected note in JSON export");
    assert_eq!(exported_first["folder_path"], "Runbooks / Linux");
    assert_eq!(json["folders"].as_array().expect("folders").len(), 2);

    let relative_error = runtime
        .export_notes_json_blocking(None, Path::new("relative.json"))
        .expect_err("relative destination");
    assert!(matches!(relative_error, RuntimeError::InvalidPath { .. }));
    let data_error = runtime
        .export_notes_json_blocking(None, &runtime.paths().data_dir.join("notes.json"))
        .expect_err("data directory destination");
    assert!(matches!(data_error, RuntimeError::InvalidPath { .. }));

    assert!(
        runtime
            .delete_note_folder_blocking(&child.id)
            .expect("delete folder")
    );
    let imported = runtime
        .import_note_markdown_blocking(&markdown_path, Some(&root.id))
        .expect("import exported markdown");
    assert_eq!(imported.title, "数据库巡检");
    assert_eq!(imported.body.expose(), first.body.expose());
    assert_eq!(imported.tags, vec!["prod", "db"]);
    assert_eq!(imported.host_id, "edge-01");
    assert_eq!(imported.local_path, "~/notes/database.md");
    assert_eq!(imported.folder_id.as_ref(), Some(&root.id));

    let plain_path = directory.path().join("plain.md");
    fs::write(&plain_path, "# 新导入\n\n来自普通 Markdown。").expect("plain markdown");
    let plain = runtime
        .import_note_markdown_blocking(&plain_path, Some(&root.id))
        .expect("import plain markdown");
    assert_eq!(plain.title, "新导入");
    assert_eq!(plain.body.expose(), "# 新导入\n\n来自普通 Markdown。");
    assert_eq!(plain.folder_id.as_ref(), Some(&root.id));
    assert_eq!(
        runtime
            .list_notes_blocking(&NoteQuery {
                tag: Some("prod".to_owned()),
                host_id: Some("edge-01".to_owned()),
                ..NoteQuery::default()
            })
            .expect("combined filter")
            .len(),
        2
    );

    let invalid_utf8 = directory.path().join("invalid.md");
    fs::write(&invalid_utf8, [0xff, 0xfe, 0xfd]).expect("invalid utf8");
    let encoding_error = runtime
        .import_note_markdown_blocking(&invalid_utf8, None)
        .expect_err("invalid encoding");
    assert!(encoding_error.to_string().contains("UTF-8"));

    let oversized = directory.path().join("oversized.md");
    fs::File::create(&oversized)
        .expect("oversized file")
        .set_len(3 * 1024 * 1024 + 1)
        .expect("set oversized length");
    let size_error = runtime
        .import_note_markdown_blocking(&oversized, None)
        .expect_err("oversized markdown");
    assert!(size_error.to_string().contains("不能超过"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link = directory.path().join("linked.md");
        symlink(&plain_path, &link).expect("symlink source");
        let link_error = runtime
            .import_note_markdown_blocking(&link, None)
            .expect_err("symlink import");
        assert!(matches!(link_error, RuntimeError::InvalidPath { .. }));
    }
}

#[test]
fn encrypted_note_drafts_survive_reopen_and_clear_after_delete() {
    let directory = tempdir().expect("tempdir");
    let body_secret = "DRAFT_PRIVATE_BODY_9281";
    let title_secret = "草稿机密标题_441";
    let runtime = open_runtime(directory.path());
    let note = runtime
        .create_note_blocking(NoteInput {
            title: "已保存笔记".to_owned(),
            body: SecretString::from("saved body"),
            ..NoteInput::default()
        })
        .expect("note");
    let existing_draft = NoteDraft {
        draft_id: note.id.as_str().to_owned(),
        note_id: Some(note.id.as_str().to_owned()),
        title: title_secret.to_owned(),
        body: SecretString::from(body_secret),
        folder_id: None,
        host_id: "edge-01".to_owned(),
        local_path: "~/notes/draft.md".to_owned(),
        tags: vec!["ops".to_owned()],
        updated_at: 10,
    };
    let new_draft = NoteDraft {
        draft_id: "new-note-1".to_owned(),
        note_id: None,
        title: "新草稿".to_owned(),
        body: SecretString::from("NEW_DRAFT_SECRET_5521"),
        folder_id: None,
        host_id: String::new(),
        local_path: String::new(),
        tags: Vec::new(),
        updated_at: 20,
    };
    runtime
        .save_note_draft_blocking(&existing_draft)
        .expect("save existing draft");
    runtime
        .save_note_draft_blocking(&new_draft)
        .expect("save new draft");

    let drafts = runtime.list_note_drafts_blocking().expect("list drafts");
    assert_eq!(drafts.len(), 2);
    assert_eq!(drafts[0].draft_id, "new-note-1");
    assert_eq!(drafts[1].body.expose(), body_secret);

    let draft_directory = runtime.paths().data_dir.join("note-drafts");
    let files = fs::read_dir(&draft_directory)
        .expect("draft directory")
        .map(|entry| entry.expect("draft entry").path())
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 2);
    for path in &files {
        let bytes = fs::read(path).expect("encrypted draft");
        assert!(
            !bytes
                .windows(body_secret.len())
                .any(|window| window == body_secret.as_bytes())
        );
        assert!(
            !bytes
                .windows(title_secret.len())
                .any(|window| window == title_secret.as_bytes())
        );
        assert!(!bytes.windows(12).any(|window| window == b"NEW_DRAFT_SE"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(path)
                    .expect("draft metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&draft_directory)
                .expect("draft directory metadata")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    drop(runtime);

    let reopened = open_runtime(directory.path());
    let drafts = reopened
        .list_note_drafts_blocking()
        .expect("drafts after reopen");
    assert_eq!(drafts.len(), 2);
    assert_eq!(drafts[1].body.expose(), body_secret);

    let mut updated = existing_draft;
    updated.body = SecretString::from("UPDATED_DRAFT_SECRET_7310");
    updated.updated_at = 30;
    reopened
        .save_note_draft_blocking(&updated)
        .expect("replace draft");
    let drafts = reopened
        .list_note_drafts_blocking()
        .expect("updated drafts");
    assert_eq!(drafts.len(), 2);
    assert_eq!(drafts[0].draft_id, note.id.as_str());
    assert_eq!(drafts[0].body.expose(), "UPDATED_DRAFT_SECRET_7310");

    assert!(
        reopened
            .delete_note_draft_blocking("new-note-1")
            .expect("delete draft")
    );
    assert!(
        !reopened
            .delete_note_draft_blocking("new-note-1")
            .expect("already deleted draft")
    );
    assert_eq!(
        reopened
            .list_note_drafts_blocking()
            .expect("remaining drafts")
            .len(),
        1
    );

    fs::write(draft_directory.join("corrupt.draft"), b"not-json").expect("corrupt draft");
    let corrupt = reopened
        .list_note_drafts_blocking()
        .expect_err("corrupt draft must fail closed");
    assert_eq!(corrupt.code(), "INTERNAL");
}

#[test]
fn folder_delete_summary_unfiles_subtree_and_preserves_other_folders() {
    let directory = tempdir().expect("tempdir");
    let runtime = open_runtime(directory.path());
    let root = runtime
        .create_note_folder_blocking("Runbooks", None, 0)
        .expect("root");
    let child = runtime
        .create_note_folder_blocking("Linux", Some(root.id.clone()), 0)
        .expect("child");
    let other = runtime
        .create_note_folder_blocking("Personal", None, 1)
        .expect("other");
    let child_note = runtime
        .create_note_blocking(NoteInput {
            title: "Child".to_owned(),
            body: SecretString::from("child body"),
            folder_id: Some(child.id.clone()),
            ..NoteInput::default()
        })
        .expect("child note");
    let other_note = runtime
        .create_note_blocking(NoteInput {
            title: "Other".to_owned(),
            body: SecretString::from("other body"),
            folder_id: Some(other.id.clone()),
            ..NoteInput::default()
        })
        .expect("other note");

    let summary = runtime
        .delete_note_folder_with_summary_blocking(&root.id)
        .expect("delete folder");
    assert_eq!(summary.deleted_folders, 2);
    assert_eq!(summary.unfiled_notes, 1);
    assert_eq!(
        runtime.list_note_folders_blocking().expect("folders").len(),
        1
    );
    let notes = runtime
        .list_notes_blocking(&NoteQuery::default())
        .expect("notes");
    assert_eq!(notes.len(), 2);
    assert!(
        runtime
            .get_note_blocking(&child_note.id)
            .expect("child lookup")
            .expect("child note")
            .folder_id
            .is_none()
    );
    assert_eq!(
        runtime
            .get_note_blocking(&other_note.id)
            .expect("other lookup")
            .expect("other note")
            .folder_id
            .as_ref(),
        Some(&NoteFolderId::parse(other.id.as_str()).expect("other id"))
    );
}

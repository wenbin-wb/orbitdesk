use std::fs;
use std::path::Path;

use orbit_domain::{
    MachineInput, NoteFolderId, NoteInput, NoteQuery, NoteSort, NoteUpdate, SecretString,
    TrashBatchDeleteRequest, TrashBatchRestoreRequest, TrashDeletePolicy, TrashEntry, TrashId,
    TrashKind, TrashPolicy, TrashRestoreConflict, TrashRestorePolicy,
};
use orbit_runtime::{NativeRuntime, RuntimeError, RuntimePaths};
use tempfile::tempdir;

fn open_runtime(root: &Path) -> NativeRuntime {
    let data = root.join("data");
    NativeRuntime::open(RuntimePaths::for_data_dir(&data)).expect("runtime")
}

fn add_host(runtime: &NativeRuntime, id: &str) -> String {
    runtime
        .create_node_blocking(MachineInput {
            name: Some(id.to_owned()),
            host: Some("192.0.2.10".to_owned()),
            port: Some(22),
            user: Some("ops".to_owned()),
            auth_method: Some("password".to_owned()),
            auth_value: Some(SecretString::from("secret")),
            ..MachineInput::default()
        })
        .expect("node")
        .id
        .to_string()
}

#[test]
fn notes_roundtrip_soft_delete_restore_and_permanent_delete() {
    let directory = tempdir().expect("tempdir");
    let runtime = open_runtime(directory.path());
    let host_id = add_host(&runtime, "edge-01");
    let root = runtime
        .create_note_folder_blocking("Runbooks", None, 0)
        .expect("folder");
    let child = runtime
        .create_note_folder_blocking("Linux", Some(root.id.clone()), 0)
        .expect("child");
    let first = runtime
        .create_note_blocking(NoteInput {
            title: "数据库巡检".to_owned(),
            body: SecretString::from("# 数据库巡检\n\n检查复制延迟。"),
            folder_id: Some(child.id.clone()),
            host_id: host_id.clone(),
            local_path: "~/notes/db.md".to_owned(),
            tags: vec!["prod".to_owned(), "db".to_owned()],
            is_favorite: true,
            is_pinned: true,
            ..NoteInput::default()
        })
        .expect("note");
    let second = runtime
        .create_note_blocking(NoteInput {
            title: "网络排障".to_owned(),
            body: SecretString::from("# 网络排障\n\n检查 DNS。"),
            folder_id: Some(root.id.clone()),
            tags: vec!["oncall".to_owned()],
            ..NoteInput::default()
        })
        .expect("note");

    assert_eq!(
        runtime.list_note_folders_blocking().expect("folders").len(),
        2
    );
    assert_eq!(
        runtime
            .list_notes_blocking(&NoteQuery::default())
            .expect("notes")
            .len(),
        2
    );
    let searched = runtime
        .list_notes_blocking(&NoteQuery {
            search: Some("复制延迟".to_owned()),
            sort: NoteSort::Recent,
            ..NoteQuery::default()
        })
        .expect("search");
    assert_eq!(searched.len(), 1);
    assert_eq!(searched[0].id, first.id);

    let updated = runtime
        .update_note_blocking(
            &first.id,
            NoteUpdate {
                title: Some("数据库巡检（交接）".to_owned()),
                tags: Some(vec!["prod".to_owned(), "handover".to_owned()]),
                is_favorite: Some(false),
                ..NoteUpdate::default()
            },
        )
        .expect("update");
    assert_eq!(updated.title, "数据库巡检（交接）");
    assert_eq!(updated.tags, vec!["prod", "handover"]);
    let viewed = runtime
        .mark_note_viewed_blocking(&first.id)
        .expect("viewed");
    assert!(viewed.last_viewed_at.is_some());

    let trashed = runtime
        .move_note_to_trash_blocking(&first.id)
        .expect("trash note");
    assert_eq!(trashed.kind, TrashKind::Note);
    let visible = runtime
        .list_notes_blocking(&NoteQuery::default())
        .expect("visible");
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, second.id);
    assert!(
        runtime
            .get_note_blocking(&first.id)
            .expect("raw note")
            .is_some()
    );
    assert_eq!(
        runtime.trash_usage_blocking().expect("usage").entry_count,
        1
    );

    let restored = runtime
        .restore_trash_entries_blocking(TrashBatchRestoreRequest {
            ids: vec![trashed.id.clone()],
            policy: TrashRestorePolicy::default(),
            occupied_paths: Vec::new(),
        })
        .expect("restore note metadata");
    assert!(restored.is_complete_success());
    assert_eq!(
        runtime
            .list_notes_blocking(&NoteQuery::default())
            .expect("notes")
            .len(),
        2
    );

    let trashed = runtime
        .move_note_to_trash_blocking(&first.id)
        .expect("trash again");
    let deleted = runtime
        .delete_trash_entries_blocking(TrashBatchDeleteRequest {
            ids: vec![trashed.id],
            policy: TrashDeletePolicy::Immediate,
        })
        .expect("permanent delete");
    assert!(deleted.is_complete_success());
    assert!(
        runtime
            .get_note_blocking(&first.id)
            .expect("note")
            .is_none()
    );

    let folder_id = NoteFolderId::parse(child.id.as_str()).expect("folder id");
    assert!(
        runtime
            .delete_note_folder_blocking(&folder_id)
            .expect("folder delete")
    );
    assert_eq!(
        runtime.list_note_folders_blocking().expect("folders").len(),
        1
    );

    let hard = runtime
        .create_note_blocking(NoteInput {
            title: "删除".to_owned(),
            body: SecretString::from("body"),
            ..NoteInput::default()
        })
        .expect("note");
    assert!(runtime.delete_note_blocking(&hard.id).expect("hard delete"));
}

#[test]
fn local_files_move_restore_rename_conflict_and_permanently_delete() {
    let directory = tempdir().expect("tempdir");
    let runtime = open_runtime(directory.path());
    let sources = directory.path().join("sources");
    fs::create_dir_all(&sources).expect("sources");
    let file = sources.join("config.yml");
    fs::write(&file, b"name: orbitdesk\n").expect("file");

    let moved = runtime
        .move_local_path_to_trash_blocking(
            &file,
            None,
            vec!["prod".to_owned()],
            Some("config".to_owned()),
        )
        .expect("move file");
    assert_eq!(moved.entry.kind, TrashKind::File);
    assert!(!file.exists());
    let payload = runtime
        .paths()
        .data_dir
        .join("trash")
        .join(&moved.entry.stored_relative_path);
    assert!(payload.is_file());

    let restored = runtime
        .restore_trash_entries_blocking(TrashBatchRestoreRequest {
            ids: vec![moved.entry.id.clone()],
            policy: TrashRestorePolicy::default(),
            occupied_paths: Vec::new(),
        })
        .expect("restore file");
    assert!(restored.is_complete_success());
    assert_eq!(
        fs::read(&file).expect("restored file"),
        b"name: orbitdesk\n"
    );
    assert!(!payload.exists());

    let folder = sources.join("folder");
    fs::create_dir_all(folder.join("nested")).expect("folder");
    fs::write(folder.join("nested").join("a.txt"), b"alpha").expect("nested");
    let moved_folder = runtime
        .move_local_path_to_trash_blocking(&folder, None, Vec::new(), None)
        .expect("move folder");
    assert_eq!(moved_folder.entry.kind, TrashKind::Directory);
    assert!(!folder.exists());
    fs::create_dir_all(&folder).expect("replacement");
    fs::write(folder.join("keep.txt"), b"keep").expect("keep");
    let restored_folder = runtime
        .restore_trash_entries_blocking(TrashBatchRestoreRequest {
            ids: vec![moved_folder.entry.id.clone()],
            policy: TrashRestorePolicy {
                conflict: TrashRestoreConflict::Rename,
            },
            occupied_paths: Vec::new(),
        })
        .expect("restore renamed folder");
    assert!(restored_folder.is_complete_success());
    let destination = restored_folder.succeeded[0]
        .destination_path
        .as_deref()
        .expect("destination");
    assert!(destination.ends_with("folder (restored)"));
    assert_eq!(fs::read(folder.join("keep.txt")).expect("keep"), b"keep");
    assert_eq!(
        fs::read(Path::new(destination).join("nested").join("a.txt")).expect("restored nested"),
        b"alpha"
    );

    let delete_me = sources.join("delete-me");
    fs::create_dir_all(&delete_me).expect("delete dir");
    fs::write(delete_me.join("secret.txt"), b"delete").expect("secret");
    let moved_delete = runtime
        .move_local_path_to_trash_blocking(&delete_me, None, Vec::new(), None)
        .expect("trash delete dir");
    let delete_payload = runtime
        .paths()
        .data_dir
        .join("trash")
        .join(&moved_delete.entry.stored_relative_path);
    let deleted = runtime
        .delete_trash_entries_blocking(TrashBatchDeleteRequest {
            ids: vec![moved_delete.entry.id],
            policy: TrashDeletePolicy::Immediate,
        })
        .expect("purge dir");
    assert!(deleted.is_complete_success());
    assert!(!delete_payload.exists());
    assert!(!delete_me.exists());
}

#[test]
fn local_trash_rejects_roots_data_directory_and_symlinks() {
    let directory = tempdir().expect("tempdir");
    let runtime = open_runtime(directory.path());
    assert!(matches!(
        runtime.move_local_path_to_trash_blocking(Path::new("/"), None, Vec::new(), None),
        Err(RuntimeError::InvalidPath { .. })
    ));
    assert!(matches!(
        runtime.move_local_path_to_trash_blocking(
            &runtime.paths().data_dir,
            None,
            Vec::new(),
            None
        ),
        Err(RuntimeError::InvalidPath { .. })
    ));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let target = directory.path().join("target.txt");
        fs::write(&target, b"target").expect("target");
        let link = directory.path().join("link.txt");
        symlink(&target, &link).expect("symlink");
        assert!(matches!(
            runtime.move_local_path_to_trash_blocking(&link, None, Vec::new(), None),
            Err(RuntimeError::InvalidPath { .. })
        ));
        assert!(fs::symlink_metadata(&link).is_ok());
        assert!(fs::symlink_metadata(&target).is_ok());
    }
}

#[test]
fn trash_policy_expiry_cleanup_and_metadata_entries_work() {
    let directory = tempdir().expect("tempdir");
    let runtime = open_runtime(directory.path());
    let saved = runtime
        .save_trash_policy_blocking(TrashPolicy {
            retention_days: 7,
            max_total_bytes: Some(1024),
            max_entries: Some(10),
            auto_purge_expired: true,
            updated_at: 0,
        })
        .expect("save policy");
    assert_eq!(saved.retention_days, 7);
    assert_eq!(
        runtime.trash_policy_blocking().expect("policy").max_entries,
        Some(10)
    );

    let expired = TrashEntry::new(
        TrashId::parse("expired-meta").expect("id"),
        TrashKind::File,
        "/remote/expired.log",
        "objects/expired-meta",
        50,
        1_000,
        Some(1_001),
        Some(orbit_domain::MachineId::parse("edge-remote").expect("node")),
        ["ops"],
        "remote metadata",
    )
    .expect("entry");
    let active = TrashEntry::new(
        TrashId::parse("active-meta").expect("id"),
        TrashKind::File,
        "/remote/active.log",
        "objects/active-meta",
        60,
        2_000,
        Some(9_000),
        Some(orbit_domain::MachineId::parse("edge-remote").expect("node")),
        Vec::<String>::new(),
        "remote metadata",
    )
    .expect("entry");
    runtime
        .add_trash_entry_metadata_blocking(expired.clone())
        .expect("expired metadata");
    runtime
        .add_trash_entry_metadata_blocking(active.clone())
        .expect("active metadata");
    let cleaned = runtime
        .cleanup_expired_trash_blocking_at(3_000)
        .expect("cleanup");
    assert_eq!(cleaned.succeeded.len(), 1);
    assert_eq!(cleaned.succeeded[0].id, expired.id);
    assert!(
        runtime
            .get_trash_entry_blocking(&active.id)
            .expect("active")
            .is_some()
    );
    assert!(
        runtime
            .get_trash_entry_blocking(&expired.id)
            .expect("expired")
            .is_none()
    );

    let remote_restore = runtime
        .restore_trash_entries_blocking(TrashBatchRestoreRequest {
            ids: vec![active.id.clone()],
            policy: TrashRestorePolicy::default(),
            occupied_paths: Vec::new(),
        })
        .expect("remote metadata restore");
    assert!(remote_restore.is_complete_success());
    assert!(
        runtime
            .get_trash_entry_blocking(&active.id)
            .expect("active")
            .is_none()
    );
}

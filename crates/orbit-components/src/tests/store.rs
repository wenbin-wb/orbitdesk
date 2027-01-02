use std::fs::{self, OpenOptions};

use crate::error::ComponentError;
use crate::store::{ComponentStore, InstallOptions};
use crate::tests::support::{
    manifest_for, manifest_for_min_app, package, signed_package, test_signer, trust_with,
};
use crate::version::Version;

const COMPONENT_ID: &str = "com.example.store";

fn unsigned_options() -> InstallOptions {
    InstallOptions::unsigned_allowed(Version::parse("3.0.0").expect("host version"), 1_500)
}

fn component_package(version: &str, content: &[u8]) -> Vec<u8> {
    let files: [(&str, &[u8]); 1] = [("bin/app", content)];
    let manifest = manifest_for(COMPONENT_ID, version, &files, "bin/app");
    package(&manifest, &files, 8, false)
}

fn component_dir(store: &ComponentStore) -> std::path::PathBuf {
    store.root().join("components").join(COMPONENT_ID)
}

#[test]
fn install_upgrade_records_current_previous_status_and_list() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    let first = store
        .install(
            &component_package("1.0.0", b"version1"),
            None,
            &unsigned_options(),
        )
        .expect("install v1");
    assert_eq!(
        first
            .current_manifest()
            .map(|manifest| manifest.version.to_string()),
        Some("1.0.0".to_owned())
    );
    assert!(first.previous.is_none());
    assert_eq!(
        fs::read(
            component_dir(&store)
                .join("releases")
                .join(&first.current.unwrap().generation)
                .join("bin/app")
        )
        .expect("installed payload"),
        b"version1"
    );

    let upgraded = store
        .install(
            &component_package("2.0.0", b"version2"),
            None,
            &unsigned_options(),
        )
        .expect("upgrade v2");
    let current = upgraded.current.as_ref().expect("current");
    let previous = upgraded.previous.as_ref().expect("previous");
    assert_eq!(current.manifest.version.to_string(), "2.0.0");
    assert_eq!(previous.manifest.version.to_string(), "1.0.0");
    assert_ne!(current.generation, previous.generation);

    let status = store.status(COMPONENT_ID).expect("status");
    assert_eq!(status, upgraded);
    let listed = store.list().expect("list");
    assert_eq!(listed, vec![upgraded.clone()]);

    let releases = component_dir(&store).join("releases");
    assert!(releases.join(&current.generation).is_dir());
    assert!(releases.join(&previous.generation).is_dir());
    assert_eq!(
        fs::read_dir(&releases).expect("releases").count(),
        2,
        "commit cleans releases older than current/previous"
    );
    assert!(
        fs::read_dir(component_dir(&store).join("staging"))
            .expect("staging")
            .next()
            .is_none()
    );
}

#[test]
fn signed_install_and_minimum_app_version_are_enforced() {
    let signer = test_signer(31, "store-release");
    let trust = trust_with(&signer);
    let files: [(&str, &[u8]); 1] = [("bin/app", b"v1")];
    let manifest = manifest_for_min_app("com.example.signed", "1.0.0", &files, "bin/app", "2.0.0");
    let archive = signed_package(&manifest, &files, &signer, 1_000, 2_000, 8, false);

    let temp = tempfile::tempdir().expect("tempdir");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    let old_host = InstallOptions::signed(Version::parse("1.9.9").expect("version"), 1_500);
    assert_eq!(
        store.install(&archive, Some(&trust), &old_host),
        Err(ComponentError::IncompatibleAppVersion)
    );
    let expired = InstallOptions::signed(Version::parse("3.0.0").expect("version"), 2_000);
    assert_eq!(
        store.install(&archive, Some(&trust), &expired),
        Err(ComponentError::SignatureExpired)
    );
    let valid = InstallOptions::signed(Version::parse("3.0.0").expect("version"), 1_500);
    let status = store
        .install(&archive, Some(&trust), &valid)
        .expect("signed install");
    assert_eq!(status.component_id, "com.example.signed");
    assert_eq!(
        fs::read(
            store
                .root()
                .join("components/com.example.signed/releases")
                .join(&status.current.expect("current").generation)
                .join("bin/app")
        )
        .expect("payload"),
        b"v1"
    );
}

#[test]
fn same_version_and_downgrade_require_explicit_force() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    let options = unsigned_options();
    store
        .install(&component_package("2.0.0", b"version2"), None, &options)
        .expect("install v2");

    assert_eq!(
        store.install(&component_package("2.0.0", b"version2"), None, &options),
        Err(ComponentError::VersionAlreadyInstalled)
    );
    assert_eq!(
        store.install(&component_package("1.0.0", b"version1"), None, &options),
        Err(ComponentError::DowngradeNotAllowed)
    );

    let mut forced = options.clone();
    forced.force = true;
    let downgraded = store
        .install(&component_package("1.0.0", b"version1"), None, &forced)
        .expect("forced downgrade");
    assert_eq!(
        downgraded
            .current_manifest()
            .map(|manifest| manifest.version.to_string()),
        Some("1.0.0".to_owned())
    );
    assert_eq!(
        downgraded
            .previous
            .as_ref()
            .map(|release| release.manifest.version.to_string()),
        Some("2.0.0".to_owned())
    );

    let old_generation = downgraded.current.expect("current").generation;
    let reinstalled = store
        .install(&component_package("1.0.0", b"version1!"), None, &forced)
        .expect("forced reinstall same version");
    assert_eq!(
        reinstalled
            .current
            .as_ref()
            .map(|release| release.manifest.version.to_string()),
        Some("1.0.0".to_owned())
    );
    assert_eq!(
        reinstalled
            .previous
            .as_ref()
            .map(|release| release.manifest.version.to_string()),
        Some("1.0.0".to_owned())
    );
    assert_ne!(
        reinstalled.current.expect("current").generation,
        old_generation
    );
}

#[test]
fn rollback_switches_versions_and_corruption_preserves_state() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    let options = unsigned_options();
    store
        .install(&component_package("1.0.0", b"version1"), None, &options)
        .expect("v1");
    store
        .install(&component_package("2.0.0", b"version2"), None, &options)
        .expect("v2");

    let rolled_back = store.rollback(COMPONENT_ID).expect("rollback");
    assert_eq!(
        rolled_back
            .current_manifest()
            .map(|manifest| manifest.version.to_string()),
        Some("1.0.0".to_owned())
    );
    assert_eq!(
        rolled_back
            .previous
            .as_ref()
            .map(|release| release.manifest.version.to_string()),
        Some("2.0.0".to_owned())
    );
    let first_current = rolled_back.current.as_ref().expect("current");
    assert_eq!(
        fs::read(
            component_dir(&store)
                .join("releases")
                .join(&first_current.generation)
                .join("bin/app")
        )
        .expect("payload"),
        b"version1"
    );

    let previous_path = component_dir(&store)
        .join("releases")
        .join(&rolled_back.previous.as_ref().expect("previous").generation)
        .join("bin/app");
    fs::write(&previous_path, b"versionX").expect("tamper same length");
    let before = store.status(COMPONENT_ID).expect("status");
    assert_eq!(
        store.rollback(COMPONENT_ID),
        Err(ComponentError::FileHashMismatch)
    );
    assert_eq!(store.status(COMPONENT_ID).expect("status"), before);
}

#[test]
fn failed_upgrade_keeps_old_version_and_cleans_staging_and_release() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    let options = unsigned_options();
    let installed = store
        .install(&component_package("1.0.0", b"stable"), None, &options)
        .expect("v1");

    let files: [(&str, &[u8]); 1] = [("bin/app", b"expected-v2")];
    let manifest = manifest_for(COMPONENT_ID, "2.0.0", &files, "bin/app");
    let wrong_payload: [(&str, &[u8]); 1] = [("bin/app", b"corrupt-v2!")];
    let broken = package(&manifest, &wrong_payload, 8, false);
    assert_eq!(
        store.install(&broken, None, &options),
        Err(ComponentError::FileHashMismatch)
    );

    let status = store.status(COMPONENT_ID).expect("status");
    assert_eq!(status, installed);
    assert!(status.previous.is_none());
    assert!(
        fs::read_dir(component_dir(&store).join("staging"))
            .expect("staging")
            .next()
            .is_none()
    );
    assert_eq!(
        fs::read_dir(component_dir(&store).join("releases"))
            .expect("releases")
            .count(),
        1
    );
}

#[test]
fn remove_deletes_current_previous_staging_and_metadata() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    let options = unsigned_options();
    store
        .install(&component_package("1.0.0", b"version1"), None, &options)
        .expect("v1");
    store
        .install(&component_package("2.0.0", b"version2"), None, &options)
        .expect("v2");
    let component = component_dir(&store);
    fs::create_dir_all(component.join("staging/orphan/payload")).expect("orphan staging");
    fs::write(component.join(".state.json.tmp-orphan"), b"{}").expect("orphan temp");

    let removed = store.remove(COMPONENT_ID).expect("remove");
    assert_eq!(removed.component_id, COMPONENT_ID);
    assert_eq!(
        removed
            .removed_current
            .map(|manifest| manifest.version.to_string()),
        Some("2.0.0".to_owned())
    );
    assert_eq!(
        removed
            .removed_previous
            .map(|manifest| manifest.version.to_string()),
        Some("1.0.0".to_owned())
    );
    assert!(!removed.cleanup_pending);
    assert!(!component.exists());
    assert_eq!(
        store.status(COMPONENT_ID),
        Err(ComponentError::ComponentNotFound)
    );
    assert!(store.list().expect("list").is_empty());
}

#[test]
fn fresh_store_reports_not_found_and_rejects_unsafe_ids() {
    let temp = tempfile::tempdir().expect("tempdir");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).expect("outside directory");
    fs::write(outside.join("sentinel"), b"untouched").expect("sentinel");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    assert_eq!(
        store.remove("../outside"),
        Err(ComponentError::InvalidComponentId)
    );
    assert!(outside.join("sentinel").exists());
    assert_eq!(
        store.remove(COMPONENT_ID),
        Err(ComponentError::ComponentNotFound)
    );
    assert_eq!(
        store.rollback(COMPONENT_ID),
        Err(ComponentError::ComponentNotFound)
    );
    store
        .install(
            &component_package("1.0.0", b"version1"),
            None,
            &unsigned_options(),
        )
        .expect("install");
    assert_eq!(
        store.rollback(COMPONENT_ID),
        Err(ComponentError::RollbackUnavailable)
    );
}

#[test]
fn recovery_cleans_staging_orphan_releases_components_temp_files_and_trash() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    let options = unsigned_options();
    store
        .install(&component_package("1.0.0", b"version1"), None, &options)
        .expect("v1");
    store
        .install(&component_package("2.0.0", b"version2"), None, &options)
        .expect("v2");

    let component = component_dir(&store);
    fs::create_dir_all(component.join("staging/orphan-stage/payload")).expect("orphan staging");
    fs::write(component.join("staging/orphan-stage/payload/file"), b"x").expect("staging file");
    fs::create_dir_all(component.join("releases/g-orphan-release")).expect("orphan release");
    fs::write(component.join("releases/g-orphan-release/file"), b"orphan")
        .expect("orphan release file");
    fs::write(component.join(".state.json.tmp-orphan"), b"{}").expect("temp state");

    let orphan_component = store.root().join("components/com.example.orphan");
    fs::create_dir_all(orphan_component.join("staging/partial")).expect("orphan component");
    let trash = store.root().join("trash/r-orphan");
    fs::create_dir_all(&trash).expect("orphan trash");
    fs::write(trash.join("file"), b"trash").expect("trash file");

    let report = store.recover().expect("recover");
    assert_eq!(report.staging_directories_removed, 1);
    assert_eq!(report.orphan_releases_removed, 1);
    assert_eq!(report.orphan_components_removed, 1);
    assert_eq!(report.temporary_state_files_removed, 1);
    assert_eq!(report.trash_entries_removed, 1);
    assert!(!component.join("staging/orphan-stage").exists());
    assert!(!component.join("releases/g-orphan-release").exists());
    assert!(!component.join(".state.json.tmp-orphan").exists());
    assert!(!orphan_component.exists());
    assert!(!trash.exists());
    assert_eq!(
        store
            .status(COMPONENT_ID)
            .expect("still installed")
            .component_id,
        COMPONENT_ID
    );
}

#[test]
fn advisory_lock_blocks_other_operations_until_released() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.root().join(".lock"))
        .expect("lock file");
    lock_file.try_lock().expect("acquire external lock");
    assert_eq!(store.recover(), Err(ComponentError::LockBusy));
    assert_eq!(
        store.install(
            &component_package("1.0.0", b"v1"),
            None,
            &unsigned_options()
        ),
        Err(ComponentError::LockBusy)
    );
    drop(lock_file);
    assert!(store.recover().is_ok());
}

#[cfg(unix)]
#[test]
fn remove_cleanup_failure_is_recovered_through_trash() {
    use std::os::unix::fs::PermissionsExt as _;

    let temp = tempfile::tempdir().expect("tempdir");
    let store = ComponentStore::open(temp.path().join("data")).expect("open store");
    let status = store
        .install(
            &component_package("1.0.0", b"version1"),
            None,
            &unsigned_options(),
        )
        .expect("install");
    let generation = status.current.expect("current").generation;
    let bin_dir = component_dir(&store)
        .join("releases")
        .join(&generation)
        .join("bin");
    fs::set_permissions(&bin_dir, fs::Permissions::from_mode(0o555)).expect("lock directory");

    let removed = store
        .remove(COMPONENT_ID)
        .expect("remove logically commits");
    if let Some(entry) = fs::read_dir(store.root().join("trash"))
        .expect("trash")
        .next()
    {
        let trashed_bin = entry
            .expect("trash entry")
            .path()
            .join("releases")
            .join(&generation)
            .join("bin");
        fs::set_permissions(trashed_bin, fs::Permissions::from_mode(0o755))
            .expect("unlock directory");
    }
    assert!(removed.cleanup_pending);
    assert_eq!(
        store.status(COMPONENT_ID),
        Err(ComponentError::ComponentNotFound)
    );

    let report = store.recover().expect("recover trash");
    assert_eq!(report.trash_entries_removed, 1);
    assert!(
        fs::read_dir(store.root().join("trash"))
            .expect("trash")
            .next()
            .is_none()
    );
}

#[cfg(unix)]
#[test]
fn symlink_targets_in_store_and_release_are_rejected() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("tempdir");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).expect("outside dir");
    fs::write(outside.join("sentinel"), b"untouched").expect("sentinel");
    let data_dir = temp.path().join("data");
    let store_root = data_dir.join("components");
    let components_root = store_root.join("components");
    fs::create_dir_all(&components_root).expect("components root");
    symlink(&outside, components_root.join("com.example.evil")).expect("symlink component");
    let store = ComponentStore::open(&data_dir).expect("open");
    assert_eq!(store.recover(), Err(ComponentError::UnsafeStorePath));
    assert!(outside.join("sentinel").exists());
    fs::remove_file(components_root.join("com.example.evil")).expect("remove symlink");

    let options = unsigned_options();
    store
        .install(&component_package("1.0.0", b"version1"), None, &options)
        .expect("v1");
    let status = store
        .install(&component_package("2.0.0", b"version2"), None, &options)
        .expect("v2");
    let previous_app = component_dir(&store)
        .join("releases")
        .join(&status.previous.expect("previous").generation)
        .join("bin/app");
    fs::remove_file(&previous_app).expect("remove payload");
    let external_payload = outside.join("payload");
    fs::write(&external_payload, b"version1").expect("external payload");
    symlink(&external_payload, &previous_app).expect("symlink payload");
    assert_eq!(
        store.rollback(COMPONENT_ID),
        Err(ComponentError::UnsafeStorePath)
    );
}

#[cfg(unix)]
#[test]
fn open_rejects_symlink_components_root() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("tempdir");
    let data = temp.path().join("data");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&data).expect("data");
    fs::create_dir_all(&outside).expect("outside");
    symlink(&outside, data.join("components")).expect("symlink root");
    assert_eq!(
        ComponentStore::open(&data).map(|_| ()),
        Err(ComponentError::UnsafeStorePath)
    );
}

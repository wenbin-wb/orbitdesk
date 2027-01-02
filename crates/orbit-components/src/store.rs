use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::error::ComponentError;
use crate::limits::ComponentLimits;
use crate::manifest::Manifest;
use crate::path::{
    relative_path_components, validate_component_id, validate_generation_id, validate_relative_path,
};
use crate::signature::TrustStore;
use crate::verify::{VerificationPolicy, preflight_package, verify_package_internal};
use crate::version::Version;

const STATE_SCHEMA_VERSION: u32 = 1;
const STATE_FILE_NAME: &str = "state.json";
const STATE_TEMP_PREFIX: &str = ".state.json.tmp-";
const LOCK_FILE_NAME: &str = ".lock";
const UNSUPPORTED_STATE_SCHEMA: &str = "unsupported component state schema version";

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOptions {
    pub verification: VerificationPolicy,
    pub host_app_version: Version,
    pub force: bool,
}

impl InstallOptions {
    pub fn signed(host_app_version: Version, now_unix_seconds: u64) -> Self {
        Self {
            verification: VerificationPolicy::required(now_unix_seconds),
            host_app_version,
            force: false,
        }
    }

    pub fn unsigned_allowed(host_app_version: Version, now_unix_seconds: u64) -> Self {
        Self {
            verification: VerificationPolicy::optional(now_unix_seconds),
            host_app_version,
            force: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledRelease {
    pub generation: String,
    pub installed_at: u64,
    pub manifest: Manifest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentStatus {
    pub component_id: String,
    pub current: Option<InstalledRelease>,
    pub previous: Option<InstalledRelease>,
}

impl ComponentStatus {
    pub fn current_manifest(&self) -> Option<&Manifest> {
        self.current.as_ref().map(|release| &release.manifest)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedComponent {
    pub component_id: String,
    pub removed_current: Option<Manifest>,
    pub removed_previous: Option<Manifest>,
    pub cleanup_pending: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub staging_directories_removed: usize,
    pub orphan_releases_removed: usize,
    pub trash_entries_removed: usize,
    pub orphan_components_removed: usize,
    pub temporary_state_files_removed: usize,
}

#[derive(Debug, Clone)]
pub struct ComponentStore {
    data_dir: PathBuf,
    root: PathBuf,
    limits: ComponentLimits,
}

impl ComponentStore {
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self, ComponentError> {
        Self::open_with_limits(data_dir, ComponentLimits::default())
    }

    pub fn open_with_limits(
        data_dir: impl AsRef<Path>,
        limits: ComponentLimits,
    ) -> Result<Self, ComponentError> {
        let requested = data_dir.as_ref();
        fs::create_dir_all(requested)?;
        let canonical_data_dir = fs::canonicalize(requested)?;
        if !fs::metadata(&canonical_data_dir)?.is_dir() {
            return Err(ComponentError::UnsafeStorePath);
        }
        let root = canonical_data_dir.join("components");
        ensure_real_dir(&root, true)?;
        Ok(Self {
            data_dir: canonical_data_dir,
            root,
            limits,
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn limits(&self) -> &ComponentLimits {
        &self.limits
    }

    pub fn install(
        &self,
        package: &[u8],
        trust: Option<&TrustStore>,
        options: &InstallOptions,
    ) -> Result<ComponentStatus, ComponentError> {
        let _lock = self.acquire_lock()?;
        self.recover_locked()?;

        let preflight = preflight_package(package, trust, &options.verification)?;
        preflight.manifest.validate_with_limits(&self.limits)?;
        if options.host_app_version < preflight.manifest.min_app_version {
            return Err(ComponentError::IncompatibleAppVersion);
        }
        let manifest = preflight.manifest;
        let components_root = self.components_root();
        ensure_real_dir(&components_root, true)?;
        let component_dir = components_root.join(&manifest.id);
        let existing_state = self.load_state(&component_dir, &manifest.id)?;
        if existing_state.is_none() && fs::symlink_metadata(&component_dir).is_ok() {
            return Err(ComponentError::UnsafeStorePath);
        }
        if let Some(state) = &existing_state {
            let Some(current) = &state.current else {
                return Err(ComponentError::InvalidComponentState);
            };
            match manifest.version.cmp(&current.manifest.version) {
                std::cmp::Ordering::Less if !options.force => {
                    return Err(ComponentError::DowngradeNotAllowed);
                }
                std::cmp::Ordering::Equal if !options.force => {
                    return Err(ComponentError::VersionAlreadyInstalled);
                }
                _ => {}
            }
        }

        ensure_real_dir(&component_dir, true)?;
        let staging_dir = component_dir.join("staging");
        let releases_dir = component_dir.join("releases");
        ensure_real_dir(&staging_dir, true)?;
        ensure_real_dir(&releases_dir, true)?;

        let suffix = unique_suffix();
        let generation = format!("g-{suffix}");
        let staging_release = staging_dir.join(&generation);
        let release_dir = releases_dir.join(&generation);
        ensure_absent(&staging_release)?;
        ensure_absent(&release_dir)?;
        fs::create_dir(&staging_release)?;

        let extracted = match verify_package_internal(
            package,
            trust,
            &options.verification,
            Some(&staging_release),
        ) {
            Ok(report) => report,
            Err(error) => {
                self.cleanup_failed_install(
                    &component_dir,
                    &staging_dir,
                    &releases_dir,
                    &staging_release,
                    None,
                    existing_state.is_none(),
                );
                return Err(error);
            }
        };
        if extracted.manifest != manifest {
            self.cleanup_failed_install(
                &component_dir,
                &staging_dir,
                &releases_dir,
                &staging_release,
                None,
                existing_state.is_none(),
            );
            return Err(ComponentError::InvalidComponentState);
        }
        if let Err(error) = sync_dir(&staging_release).and_then(|()| {
            fs::rename(&staging_release, &release_dir)?;
            sync_dir(&releases_dir)
        }) {
            self.cleanup_failed_install(
                &component_dir,
                &staging_dir,
                &releases_dir,
                &staging_release,
                Some(&release_dir),
                existing_state.is_none(),
            );
            return Err(error);
        }

        let new_release = InstalledRelease {
            generation,
            installed_at: options.verification.now_unix_seconds,
            manifest,
        };
        let had_existing_state = existing_state.is_some();
        let new_state = StateFile {
            schema_version: STATE_SCHEMA_VERSION,
            component_id: new_release.manifest.id.clone(),
            current: Some(new_release),
            previous: existing_state.and_then(|state| state.current),
        };
        if let Err(error) = write_state_atomic(&component_dir, &new_state, &self.limits) {
            self.cleanup_failed_install(
                &component_dir,
                &staging_dir,
                &releases_dir,
                &staging_release,
                Some(&release_dir),
                !had_existing_state,
            );
            return Err(error);
        }

        let status = status_from_state(&new_state);
        let _ = cleanup_component_orphans(&component_dir, &new_state);
        Ok(status)
    }

    pub fn rollback(&self, component_id: &str) -> Result<ComponentStatus, ComponentError> {
        validate_component_id(component_id, self.limits.max_component_id_bytes)?;
        let _lock = self.acquire_lock()?;
        self.recover_locked()?;

        let component_dir = self.components_root().join(component_id);
        let Some(mut state) = self.load_state(&component_dir, component_id)? else {
            return Err(ComponentError::ComponentNotFound);
        };
        let Some(current) = state.current.as_ref() else {
            return Err(ComponentError::InvalidComponentState);
        };
        let Some(previous) = state.previous.as_ref() else {
            return Err(ComponentError::RollbackUnavailable);
        };
        verify_release_payload(&component_dir, current, &self.limits)?;
        verify_release_payload(&component_dir, previous, &self.limits)?;

        std::mem::swap(&mut state.current, &mut state.previous);
        write_state_atomic(&component_dir, &state, &self.limits)?;
        Ok(status_from_state(&state))
    }

    pub fn remove(&self, component_id: &str) -> Result<RemovedComponent, ComponentError> {
        validate_component_id(component_id, self.limits.max_component_id_bytes)?;
        let _lock = self.acquire_lock()?;
        self.recover_locked()?;

        let components_root = self.components_root();
        ensure_real_dir(&components_root, true)?;
        let component_dir = components_root.join(component_id);
        let state = self.load_state(&component_dir, component_id)?;
        let directory_exists = match fs::symlink_metadata(&component_dir) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(ComponentError::UnsafeStorePath);
                }
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if state.is_none() && !directory_exists {
            return Err(ComponentError::ComponentNotFound);
        }

        let removed_current = state
            .as_ref()
            .and_then(|state| state.current.as_ref())
            .map(|release| release.manifest.clone());
        let removed_previous = state
            .as_ref()
            .and_then(|state| state.previous.as_ref())
            .map(|release| release.manifest.clone());

        let trash_root = self.root.join("trash");
        ensure_real_dir(&trash_root, true)?;
        let trash_entry = trash_root.join(format!("r-{}", unique_suffix()));
        ensure_absent(&trash_entry)?;
        fs::rename(&component_dir, &trash_entry)?;
        let _ = sync_dir(&components_root);
        let _ = sync_dir(&trash_root);

        let cleanup_pending = remove_tree(&trash_entry).is_err();
        if !cleanup_pending {
            let _ = sync_dir(&trash_root);
        }
        Ok(RemovedComponent {
            component_id: component_id.to_owned(),
            removed_current,
            removed_previous,
            cleanup_pending,
        })
    }

    pub fn status(&self, component_id: &str) -> Result<ComponentStatus, ComponentError> {
        validate_component_id(component_id, self.limits.max_component_id_bytes)?;
        let _lock = self.acquire_lock()?;
        let component_dir = self.components_root().join(component_id);
        let state = self
            .load_state(&component_dir, component_id)?
            .ok_or(ComponentError::ComponentNotFound)?;
        Ok(status_from_state(&state))
    }

    pub fn list(&self) -> Result<Vec<ComponentStatus>, ComponentError> {
        let _lock = self.acquire_lock()?;
        let components_root = self.components_root();
        match fs::symlink_metadata(&components_root) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(ComponentError::UnsafeStorePath);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        }

        let mut statuses = BTreeMap::new();
        for entry in fs::read_dir(&components_root)? {
            let entry = entry?;
            let component_id = entry
                .file_name()
                .into_string()
                .map_err(|_| ComponentError::UnsafeStorePath)?;
            validate_component_id(&component_id, self.limits.max_component_id_bytes)
                .map_err(|_| ComponentError::UnsafeStorePath)?;
            let component_dir = entry.path();
            let metadata = fs::symlink_metadata(&component_dir)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(ComponentError::UnsafeStorePath);
            }
            if let Some(state) = self.load_state(&component_dir, &component_id)? {
                statuses.insert(component_id, status_from_state(&state));
            }
        }
        Ok(statuses.into_values().collect())
    }

    pub fn recover(&self) -> Result<RecoveryReport, ComponentError> {
        let _lock = self.acquire_lock()?;
        self.recover_locked()
    }

    fn components_root(&self) -> PathBuf {
        self.root.join("components")
    }

    fn acquire_lock(&self) -> Result<StoreLock, ComponentError> {
        ensure_real_dir(&self.root, true)?;
        let lock_path = self.root.join(LOCK_FILE_NAME);
        match fs::symlink_metadata(&lock_path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(ComponentError::UnsafeStorePath);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        let metadata = fs::symlink_metadata(&lock_path)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(ComponentError::UnsafeStorePath);
        }
        match file.try_lock() {
            Ok(()) => Ok(StoreLock { _file: file }),
            Err(TryLockError::WouldBlock) => Err(ComponentError::LockBusy),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    fn load_state(
        &self,
        component_dir: &Path,
        expected_component_id: &str,
    ) -> Result<Option<StateFile>, ComponentError> {
        match fs::symlink_metadata(component_dir) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(ComponentError::UnsafeStorePath);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let state_path = component_dir.join(STATE_FILE_NAME);
        let metadata = match fs::symlink_metadata(&state_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(ComponentError::UnsafeStorePath);
        }
        if metadata.len() > self.limits.max_state_bytes as u64 {
            return Err(ComponentError::InvalidComponentState);
        }
        let mut bytes = Vec::new();
        File::open(&state_path)?
            .take(self.limits.max_state_bytes as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > self.limits.max_state_bytes {
            return Err(ComponentError::InvalidComponentState);
        }
        let state: StateFile = serde_json::from_slice(&bytes).map_err(|error| {
            if error.to_string().contains(UNSUPPORTED_STATE_SCHEMA) {
                ComponentError::UnsupportedStateSchema
            } else {
                ComponentError::InvalidComponentState
            }
        })?;
        validate_state(&state, expected_component_id, &self.limits)?;
        Ok(Some(state))
    }

    fn cleanup_failed_install(
        &self,
        component_dir: &Path,
        staging_dir: &Path,
        releases_dir: &Path,
        staging_release: &Path,
        release_dir: Option<&Path>,
        remove_component_if_empty: bool,
    ) {
        let _ = remove_tree(staging_release);
        if let Some(release_dir) = release_dir {
            let _ = remove_tree(release_dir);
        }
        if remove_component_if_empty {
            let _ = fs::remove_dir(staging_dir);
            let _ = fs::remove_dir(releases_dir);
            let _ = fs::remove_dir(component_dir);
        }
    }

    fn recover_locked(&self) -> Result<RecoveryReport, ComponentError> {
        ensure_real_dir(&self.root, true)?;
        let components_root = self.components_root();
        ensure_real_dir(&components_root, true)?;
        let mut report = RecoveryReport::default();

        let trash_root = self.root.join("trash");
        match fs::symlink_metadata(&trash_root) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(ComponentError::UnsafeStorePath);
            }
            Ok(_) => {
                for entry in fs::read_dir(&trash_root)? {
                    remove_tree(&entry?.path())?;
                    report.trash_entries_removed += 1;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        for entry in fs::read_dir(&components_root)? {
            let entry = entry?;
            let component_id = entry
                .file_name()
                .into_string()
                .map_err(|_| ComponentError::UnsafeStorePath)?;
            validate_component_id(&component_id, self.limits.max_component_id_bytes)
                .map_err(|_| ComponentError::UnsafeStorePath)?;
            let component_dir = entry.path();
            let metadata = fs::symlink_metadata(&component_dir)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(ComponentError::UnsafeStorePath);
            }

            let state_path = component_dir.join(STATE_FILE_NAME);
            let has_state = match fs::symlink_metadata(&state_path) {
                Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                    return Err(ComponentError::UnsafeStorePath);
                }
                Ok(_) => true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => return Err(error.into()),
            };
            if !has_state {
                remove_tree(&component_dir)?;
                report.orphan_components_removed += 1;
                continue;
            }
            let state = self
                .load_state(&component_dir, &component_id)?
                .ok_or(ComponentError::InvalidComponentState)?;

            let staging_dir = component_dir.join("staging");
            if let Some(removed) = remove_child_entries(&staging_dir)? {
                report.staging_directories_removed += removed;
            }
            for entry in fs::read_dir(&component_dir)? {
                let entry = entry?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| ComponentError::UnsafeStorePath)?;
                if name.starts_with(STATE_TEMP_PREFIX) {
                    remove_tree(&entry.path())?;
                    report.temporary_state_files_removed += 1;
                }
            }
            let orphan_releases = cleanup_component_orphans(&component_dir, &state)?;
            report.orphan_releases_removed += orphan_releases;
        }
        sync_dir(&components_root)?;
        Ok(report)
    }
}

#[derive(Clone, Serialize)]
struct StateFile {
    schema_version: u32,
    component_id: String,
    current: Option<InstalledRelease>,
    previous: Option<InstalledRelease>,
}

impl<'de> Deserialize<'de> for StateFile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = StateFileWire::deserialize(deserializer)?;
        Ok(Self {
            schema_version: STATE_SCHEMA_VERSION,
            component_id: wire.component_id,
            current: wire.current,
            previous: wire.previous,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateFileWire {
    #[serde(rename = "schema_version")]
    _schema_version: StateSchema,
    component_id: String,
    current: Option<InstalledRelease>,
    previous: Option<InstalledRelease>,
}

struct StateSchema;

impl<'de> Deserialize<'de> for StateSchema {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let version = u32::deserialize(deserializer)?;
        if version != STATE_SCHEMA_VERSION {
            return Err(de::Error::custom(UNSUPPORTED_STATE_SCHEMA));
        }
        Ok(Self)
    }
}

struct StoreLock {
    _file: File,
}

fn validate_state(
    state: &StateFile,
    expected_component_id: &str,
    limits: &ComponentLimits,
) -> Result<(), ComponentError> {
    if state.schema_version != STATE_SCHEMA_VERSION
        || state.component_id != expected_component_id
        || state.current.is_none() && state.previous.is_some()
    {
        return Err(ComponentError::InvalidComponentState);
    }
    validate_component_id(&state.component_id, limits.max_component_id_bytes)
        .map_err(|_| ComponentError::InvalidComponentState)?;

    let mut generations = BTreeSet::new();
    for release in [state.current.as_ref(), state.previous.as_ref()]
        .into_iter()
        .flatten()
    {
        validate_generation_id(&release.generation)?;
        if release.manifest.id != state.component_id || !generations.insert(&release.generation) {
            return Err(ComponentError::InvalidComponentState);
        }
        release
            .manifest
            .validate_with_limits(limits)
            .map_err(|_| ComponentError::InvalidComponentState)?;
    }
    Ok(())
}

fn status_from_state(state: &StateFile) -> ComponentStatus {
    ComponentStatus {
        component_id: state.component_id.clone(),
        current: state.current.clone(),
        previous: state.previous.clone(),
    }
}

fn write_state_atomic(
    component_dir: &Path,
    state: &StateFile,
    limits: &ComponentLimits,
) -> Result<(), ComponentError> {
    ensure_real_dir(component_dir, false)?;
    let bytes = serde_json::to_vec(state).map_err(|_| ComponentError::SerializationFailed)?;
    if bytes.len() > limits.max_state_bytes {
        return Err(ComponentError::InvalidComponentState);
    }
    let temporary = component_dir.join(format!("{STATE_TEMP_PREFIX}{}", unique_suffix()));
    let final_path = component_dir.join(STATE_FILE_NAME);
    let write_result = (|| -> Result<(), ComponentError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, &final_path)?;
        let _ = sync_dir(component_dir);
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result
}

fn verify_release_payload(
    component_dir: &Path,
    release: &InstalledRelease,
    limits: &ComponentLimits,
) -> Result<(), ComponentError> {
    validate_generation_id(&release.generation)?;
    release.manifest.validate_with_limits(limits)?;
    let releases_dir = component_dir.join("releases");
    let releases_metadata = match fs::symlink_metadata(&releases_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ComponentError::MissingInstalledFile);
        }
        Err(error) => return Err(error.into()),
    };
    if releases_metadata.file_type().is_symlink() || !releases_metadata.is_dir() {
        return Err(ComponentError::UnsafeStorePath);
    }
    let release_dir = releases_dir.join(&release.generation);
    let metadata = match fs::symlink_metadata(&release_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ComponentError::MissingInstalledFile);
        }
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ComponentError::UnsafeStorePath);
    }
    let canonical_component = fs::canonicalize(component_dir)?;
    let canonical_release = fs::canonicalize(&release_dir)?;
    if !canonical_release.starts_with(&canonical_component)
        || canonical_release == canonical_component
    {
        return Err(ComponentError::UnsafeStorePath);
    }

    let expected = release
        .manifest
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect::<BTreeSet<_>>();
    let expected_directories = expected
        .iter()
        .flat_map(|path| directory_prefixes(path))
        .collect::<BTreeSet<String>>();
    let mut actual = BTreeSet::new();
    collect_release_files(
        &canonical_release,
        "",
        &expected_directories,
        limits,
        &mut actual,
    )?;
    if actual.iter().any(|path| !expected.contains(path.as_str())) {
        return Err(ComponentError::UnexpectedInstalledFile);
    }
    if expected.iter().any(|path| !actual.contains(*path)) {
        return Err(ComponentError::MissingInstalledFile);
    }

    for manifest_file in &release.manifest.files {
        validate_relative_path(&manifest_file.path, limits.max_path_bytes)?;
        let path = join_relative(&canonical_release, &manifest_file.path);
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(ComponentError::UnsafeStorePath);
        }
        if metadata.len() != manifest_file.size {
            return Err(ComponentError::FileSizeMismatch);
        }
        let canonical_file = fs::canonicalize(&path)?;
        if !canonical_file.starts_with(&canonical_release) {
            return Err(ComponentError::UnsafeStorePath);
        }
        let mut file = File::open(&path)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 32 * 1024];
        let mut total = 0_u64;
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            total = total
                .checked_add(read as u64)
                .ok_or(ComponentError::FileSizeMismatch)?;
            if total > manifest_file.size {
                return Err(ComponentError::FileSizeMismatch);
            }
            hasher.update(&buffer[..read]);
        }
        if total != manifest_file.size {
            return Err(ComponentError::FileSizeMismatch);
        }
        if hex::encode(hasher.finalize()) != manifest_file.sha256 {
            return Err(ComponentError::FileHashMismatch);
        }
    }
    Ok(())
}

fn collect_release_files(
    directory: &Path,
    prefix: &str,
    expected_directories: &BTreeSet<String>,
    limits: &ComponentLimits,
    actual: &mut BTreeSet<String>,
) -> Result<(), ComponentError> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| ComponentError::UnsafeStorePath)?;
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        validate_relative_path(&relative, limits.max_path_bytes)
            .map_err(|_| ComponentError::UnsafeStorePath)?;
        let metadata = fs::symlink_metadata(entry.path())?;
        if metadata.file_type().is_symlink() {
            return Err(ComponentError::UnsafeStorePath);
        }
        if metadata.is_dir() {
            if !expected_directories.contains(relative.as_str()) {
                return Err(ComponentError::UnexpectedInstalledFile);
            }
            collect_release_files(
                &entry.path(),
                &relative,
                expected_directories,
                limits,
                actual,
            )?;
        } else if metadata.is_file() {
            actual.insert(relative);
        } else {
            return Err(ComponentError::UnsafeStorePath);
        }
    }
    Ok(())
}

fn cleanup_component_orphans(
    component_dir: &Path,
    state: &StateFile,
) -> Result<usize, ComponentError> {
    let releases_dir = component_dir.join("releases");
    let metadata = match fs::symlink_metadata(&releases_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ComponentError::UnsafeStorePath);
    }
    let referenced = [state.current.as_ref(), state.previous.as_ref()]
        .into_iter()
        .flatten()
        .map(|release| release.generation.as_str())
        .collect::<BTreeSet<_>>();
    let mut removed = 0;
    for entry in fs::read_dir(&releases_dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| ComponentError::UnsafeStorePath)?;
        validate_generation_id(&name).map_err(|_| ComponentError::UnsafeStorePath)?;
        if !referenced.contains(name.as_str()) {
            remove_tree(&entry.path())?;
            removed += 1;
        }
    }
    for generation in referenced {
        let path = releases_dir.join(generation);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(ComponentError::UnsafeStorePath);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(removed)
}

fn remove_child_entries(directory: &Path) -> Result<Option<usize>, ComponentError> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ComponentError::UnsafeStorePath);
    }
    let mut removed = 0;
    for entry in fs::read_dir(directory)? {
        remove_tree(&entry?.path())?;
        removed += 1;
    }
    Ok(Some(removed))
}

fn remove_tree(path: &Path) -> Result<(), ComponentError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        fs::remove_file(path)?;
        return Ok(());
    }
    for entry in fs::read_dir(path)? {
        remove_tree(&entry?.path())?;
    }
    fs::remove_dir(path)?;
    Ok(())
}

fn ensure_real_dir(path: &Path, create: bool) -> Result<(), ComponentError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                Err(ComponentError::UnsafeStorePath)
            } else {
                Ok(())
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
            match fs::create_dir(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    ensure_real_dir(path, false)
                }
                Err(error) => Err(error.into()),
            }
        }
        Err(error) => Err(error.into()),
    }
}

fn ensure_absent(path: &Path) -> Result<(), ComponentError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(ComponentError::UnsafeStorePath),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn sync_dir(path: &Path) -> Result<(), ComponentError> {
    if cfg!(windows) {
        return Ok(());
    }
    File::open(path)?.sync_all()?;
    Ok(())
}

fn unique_suffix() -> String {
    let sequence = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{}-{}-{}-{}",
        elapsed.as_secs(),
        elapsed.subsec_nanos(),
        std::process::id(),
        sequence
    )
}

fn directory_prefixes(path: &str) -> Vec<String> {
    let components = path.split('/').collect::<Vec<_>>();
    (1..components.len())
        .map(|length| components[..length].join("/"))
        .collect()
}

fn join_relative(root: &Path, relative: &str) -> PathBuf {
    relative_path_components(relative).fold(root.to_path_buf(), |mut path, component| {
        path.push(component);
        path
    })
}

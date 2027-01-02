use std::cmp::Ordering as CmpOrdering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::{SystemTime, UNIX_EPOCH};

use orbit_components::{
    ComponentError, ComponentLimits, ComponentStatus, ComponentStore, InstallOptions, Manifest,
    ManifestFile, RecoveryReport, SignaturePolicy, TRUST_SCHEMA_VERSION, TrustStore,
    VerificationPolicy, Version, verify_package,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::{NativeRuntime, RuntimeError};

const COMPONENT_ROOT_DIRECTORY: &str = "components";
const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

pub const COMPONENT_TRUST_FILE_NAME: &str = "trust.json";
pub const COMPONENT_AUDIT_FILE_NAME: &str = "audit.json";
pub const COMPONENT_INDEX_FILE_NAME: &str = "index.json";
pub const COMPONENT_RUNTIME_LOCK_FILE_NAME: &str = ".runtime.lock";
pub const COMPONENT_TRUST_SCHEMA_VERSION: u32 = TRUST_SCHEMA_VERSION;
pub const COMPONENT_AUDIT_SCHEMA_VERSION: u32 = 1;
pub const COMPONENT_INDEX_SCHEMA_VERSION: u32 = 1;
pub const COMPONENT_AUDIT_MAX_ENTRIES: usize = 512;
pub const COMPONENT_AUDIT_MAX_BYTES: usize = 2 * MIB;
pub const COMPONENT_INDEX_MAX_BYTES: usize = 2 * MIB;
pub const COMPONENT_DEFAULT_MAX_PACKAGE_BYTES: usize = 256 * MIB;

static TEMPORARY_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Signature trust behavior used by package validation and installation.
///
/// `allow_untrusted` only permits a package without `signature.json`. If a
/// signature is present it is still verified against the current trust store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentTrustPolicy {
    pub allow_untrusted: bool,
    pub max_package_bytes: usize,
    pub now_unix_seconds: Option<u64>,
}

impl Default for ComponentTrustPolicy {
    fn default() -> Self {
        Self::required()
    }
}

impl ComponentTrustPolicy {
    pub const fn required() -> Self {
        Self {
            allow_untrusted: false,
            max_package_bytes: COMPONENT_DEFAULT_MAX_PACKAGE_BYTES,
            now_unix_seconds: None,
        }
    }

    pub const fn allow_untrusted() -> Self {
        Self {
            allow_untrusted: true,
            max_package_bytes: COMPONENT_DEFAULT_MAX_PACKAGE_BYTES,
            now_unix_seconds: None,
        }
    }

    pub const fn with_max_package_bytes(mut self, max_package_bytes: usize) -> Self {
        self.max_package_bytes = max_package_bytes;
        self
    }

    pub const fn at(mut self, now_unix_seconds: u64) -> Self {
        self.now_unix_seconds = Some(now_unix_seconds);
        self
    }

    fn limits(&self) -> ComponentLimits {
        ComponentLimits {
            max_package_bytes: normalized_max_package_bytes(self.max_package_bytes),
            ..ComponentLimits::default()
        }
    }
}

/// Options for installing a component package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentInstallOptions {
    pub force: bool,
    pub allow_untrusted: bool,
    pub host_app_version: Option<String>,
    pub now_unix_seconds: Option<u64>,
    pub max_package_bytes: usize,
}

impl Default for ComponentInstallOptions {
    fn default() -> Self {
        Self {
            force: false,
            allow_untrusted: false,
            host_app_version: None,
            now_unix_seconds: None,
            max_package_bytes: COMPONENT_DEFAULT_MAX_PACKAGE_BYTES,
        }
    }
}

impl ComponentInstallOptions {
    pub fn with_force(mut self, force: bool) -> Self {
        self.force = force;
        self
    }

    pub fn with_allow_untrusted(mut self, allow_untrusted: bool) -> Self {
        self.allow_untrusted = allow_untrusted;
        self
    }

    pub fn with_host_app_version(mut self, version: impl Into<String>) -> Self {
        self.host_app_version = Some(version.into());
        self
    }

    pub fn at(mut self, now_unix_seconds: u64) -> Self {
        self.now_unix_seconds = Some(now_unix_seconds);
        self
    }

    pub fn with_max_package_bytes(mut self, max_package_bytes: usize) -> Self {
        self.max_package_bytes = max_package_bytes;
        self
    }
}

/// In-memory or local-file component package source.
#[derive(Debug, Clone, Copy)]
pub enum ComponentPackageSource<'a> {
    Path(&'a Path),
    Bytes(&'a [u8]),
}

impl<'a> From<&'a Path> for ComponentPackageSource<'a> {
    fn from(path: &'a Path) -> Self {
        Self::Path(path)
    }
}

impl<'a> From<&'a [u8]> for ComponentPackageSource<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self::Bytes(bytes)
    }
}

impl<'a> From<&'a Vec<u8>> for ComponentPackageSource<'a> {
    fn from(bytes: &'a Vec<u8>) -> Self {
        Self::Bytes(bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentPackageFileInfo {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentManifestInfo {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub min_app_version: String,
    pub entry: String,
    pub description: String,
    pub files: Vec<ComponentPackageFileInfo>,
}

impl From<&Manifest> for ComponentManifestInfo {
    fn from(manifest: &Manifest) -> Self {
        Self {
            schema_version: manifest.schema_version,
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.to_string(),
            min_app_version: manifest.min_app_version.to_string(),
            entry: manifest.entry.clone(),
            description: manifest.description.clone(),
            files: manifest
                .files
                .iter()
                .map(|file| ComponentPackageFileInfo {
                    path: file.path.clone(),
                    size: file.size,
                    sha256: file.sha256.clone(),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentInstalledRelease {
    pub generation: String,
    pub installed_at: u64,
    pub manifest: ComponentManifestInfo,
    pub manifest_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentStatusView {
    pub component_id: String,
    pub name: Option<String>,
    pub current: Option<ComponentInstalledRelease>,
    pub previous: Option<ComponentInstalledRelease>,
    pub rollback_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentInstallResult {
    pub status: ComponentStatusView,
    pub untrusted_override: bool,
}

/// Result of an idempotent component removal attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentRemovalResult {
    pub component_id: String,
    pub removed: bool,
    pub removed_current: Option<ComponentManifestInfo>,
    pub removed_previous: Option<ComponentManifestInfo>,
    pub cleanup_pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ComponentRecoveryResult {
    pub staging_directories_removed: usize,
    pub orphan_releases_removed: usize,
    pub trash_entries_removed: usize,
    pub orphan_components_removed: usize,
    pub temporary_state_files_removed: usize,
}

impl From<RecoveryReport> for ComponentRecoveryResult {
    fn from(report: RecoveryReport) -> Self {
        Self {
            staging_directories_removed: report.staging_directories_removed,
            orphan_releases_removed: report.orphan_releases_removed,
            trash_entries_removed: report.trash_entries_removed,
            orphan_components_removed: report.orphan_components_removed,
            temporary_state_files_removed: report.temporary_state_files_removed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentSignatureInfo {
    pub key_id: String,
    pub issued_at: u64,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentValidationReport {
    pub valid: bool,
    pub signature_required: bool,
    pub signature_verified: bool,
    pub signature: Option<ComponentSignatureInfo>,
    pub manifest: Option<ComponentManifestInfo>,
    pub manifest_digest: Option<String>,
    pub file_count: usize,
    pub total_uncompressed_bytes: u64,
    pub package_size_bytes: u64,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentTrustedKey {
    pub key_id: String,
    pub public_key: String,
    #[serde(default = "default_public_key_encoding")]
    pub public_key_encoding: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl fmt::Debug for ComponentTrustedKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ComponentTrustedKey")
            .field("key_id", &self.key_id)
            .field("public_key", &"[REDACTED]")
            .field("public_key_encoding", &self.public_key_encoding)
            .field("note", &self.note)
            .finish()
    }
}

fn default_public_key_encoding() -> String {
    "hex".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentTrustRevocation {
    pub key_id: String,
    pub revoked_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentTrustRegistry {
    pub schema_version: u32,
    pub keys: Vec<ComponentTrustedKey>,
    pub revocations: Vec<ComponentTrustRevocation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentAuditOperation {
    Install,
    Rollback,
    Remove,
    TrustAdd,
    TrustRevoke,
    TrustRemove,
    TrustImport,
    Recover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentAuditOutcome {
    Success,
    Failure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentAuditEvent {
    pub timestamp: u64,
    pub operation: ComponentAuditOperation,
    pub outcome: ComponentAuditOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub untrusted_override: bool,
}

impl RuntimeError {
    /// Returns a stable component-layer error code when this error originated
    /// from a component operation, without parsing human-readable details.
    pub fn component_code(&self) -> Option<&str> {
        match self {
            Self::InvalidArgument(message) | Self::Internal(message) => {
                let (code, _) = message.split_once(':')?;
                valid_error_code(code).then_some(code)
            }
            Self::InvalidPath { .. } | Self::Io { .. } | Self::Locked => Some(self.code()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentAuditDocument {
    schema_version: u32,
    events: Vec<ComponentAuditEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentUpdateStatus {
    UpdateAvailable,
    UpToDate,
    UnknownComponent,
    DowngradeRejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentUpdateCheck {
    pub component_id: String,
    pub name: Option<String>,
    pub installed_version: Option<String>,
    pub candidate_version: String,
    pub status: ComponentUpdateStatus,
}

#[derive(Debug)]
struct ComponentPaths {
    data_dir: PathBuf,
    root: PathBuf,
}

#[derive(Debug)]
struct UpdateCandidate {
    component_id: String,
    name: Option<String>,
    version: Version,
}

enum RootFileRead {
    Missing,
    TooLarge,
    Bytes(Vec<u8>),
}

enum PackageRead<'a> {
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
    TooLarge { size: u64 },
}

impl PackageRead<'_> {
    fn as_slice(&self) -> Option<&[u8]> {
        match self {
            Self::Borrowed(bytes) => Some(bytes),
            Self::Owned(bytes) => Some(bytes),
            Self::TooLarge { .. } => None,
        }
    }

    fn size(&self) -> u64 {
        match self {
            Self::Borrowed(bytes) => bytes.len() as u64,
            Self::Owned(bytes) => bytes.len() as u64,
            Self::TooLarge { size } => *size,
        }
    }
}

impl NativeRuntime {
    /// Returns one installed component with its current/previous releases and
    /// whether rollback is available.
    pub fn component_status_blocking(
        &self,
        component_id: &str,
    ) -> Result<ComponentStatusView, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let store = open_component_store(&paths, ComponentLimits::default())?;
        let result = store.status(component_id);
        let status = complete_store_result(result, &paths)?;
        status_view(status)
    }

    /// Lists installed components ordered by display name and then component ID.
    pub fn list_components_blocking(&self) -> Result<Vec<ComponentStatusView>, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let statuses = list_component_statuses(&paths, ComponentLimits::default())?;
        let mut views = statuses
            .into_iter()
            .map(status_view)
            .collect::<Result<Vec<_>, _>>()?;
        views.sort_by(|left, right| {
            let left_name = left.name.as_deref().unwrap_or(&left.component_id);
            let right_name = right.name.as_deref().unwrap_or(&right.component_id);
            left_name
                .to_lowercase()
                .cmp(&right_name.to_lowercase())
                .then_with(|| left.component_id.cmp(&right.component_id))
        });
        Ok(views)
    }

    /// Validates a package from memory or an absolute ordinary file without
    /// creating directories, locks, audit entries, or installed state.
    pub fn component_validate_package_blocking(
        &self,
        source: ComponentPackageSource<'_>,
        trust_policy: ComponentTrustPolicy,
    ) -> Result<ComponentValidationReport, RuntimeError> {
        self.repository()?;
        let paths = component_paths(&self.paths().data_dir, false)?;
        let limits = trust_policy.limits();
        let max_package_bytes = limits.max_package_bytes;
        let package = load_package_source(source, max_package_bytes)?;
        let Some(bytes) = package.as_slice() else {
            return Ok(invalid_validation_report(
                &ComponentError::PackageTooLarge,
                package.size(),
                !trust_policy.allow_untrusted,
            ));
        };
        let trust = read_trust_store(paths.as_ref(), &limits)?;
        let now = trust_policy.now_unix_seconds.unwrap_or_else(unix_seconds);
        let verification_policy = VerificationPolicy {
            limits,
            signature_policy: if trust_policy.allow_untrusted {
                SignaturePolicy::Optional
            } else {
                SignaturePolicy::Required
            },
            now_unix_seconds: now,
        };
        match verify_package(bytes, Some(&trust), &verification_policy) {
            Ok(report) => {
                let manifest_digest = manifest_digest(&report.manifest)?;
                let signature = report.signature.map(|signature| ComponentSignatureInfo {
                    key_id: signature.key_id,
                    issued_at: signature.issued_at,
                    expires_at: signature.expires_at,
                });
                Ok(ComponentValidationReport {
                    valid: true,
                    signature_required: !trust_policy.allow_untrusted,
                    signature_verified: signature.is_some(),
                    signature,
                    manifest: Some(ComponentManifestInfo::from(&report.manifest)),
                    manifest_digest: Some(manifest_digest),
                    file_count: report.file_count,
                    total_uncompressed_bytes: report.total_uncompressed_bytes,
                    package_size_bytes: report.package_size_bytes,
                    error_code: None,
                    error_message: None,
                })
            }
            Err(error) => Ok(invalid_validation_report(
                &error,
                bytes.len() as u64,
                !trust_policy.allow_untrusted,
            )),
        }
    }

    /// Installs a signed component transactionally. `force` only changes
    /// version ordering; signature validation still applies.
    pub fn component_install_blocking(
        &self,
        package_path: &Path,
        options: ComponentInstallOptions,
    ) -> Result<ComponentInstallResult, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let base_limits = ComponentLimits::default();
        let mut audit = read_audit_locked(&paths, &base_limits)?;
        let trust = match read_trust_store(Some(&paths), &base_limits) {
            Ok(trust) => trust,
            Err(error) => {
                let event = audit_failure_event(
                    ComponentAuditOperation::Install,
                    None,
                    None,
                    None,
                    error_code_from_runtime(&error),
                    options.allow_untrusted,
                );
                record_audit_best_effort(&paths, &mut audit, event);
                return Err(error);
            }
        };

        let max_package_bytes = normalized_max_package_bytes(options.max_package_bytes);
        let package = match read_package_path(package_path, max_package_bytes) {
            Ok(package) => package,
            Err(error) => {
                let event = audit_failure_event(
                    ComponentAuditOperation::Install,
                    None,
                    None,
                    None,
                    error_code_from_runtime(&error),
                    options.allow_untrusted,
                );
                record_audit_best_effort(&paths, &mut audit, event);
                return Err(error);
            }
        };
        let package_bytes = match package {
            PackageRead::Borrowed(bytes) => bytes.to_vec(),
            PackageRead::Owned(bytes) => bytes,
            PackageRead::TooLarge { size: _ } => {
                let error = component_runtime_error(ComponentError::PackageTooLarge);
                let event = audit_failure_event(
                    ComponentAuditOperation::Install,
                    None,
                    None,
                    None,
                    ComponentError::PackageTooLarge.code().to_owned(),
                    options.allow_untrusted,
                );
                record_audit_best_effort(&paths, &mut audit, event);
                return Err(error);
            }
        };

        let host_app_version = match resolve_host_app_version(&options, &base_limits) {
            Ok(version) => version,
            Err(error) => {
                let event = audit_failure_event(
                    ComponentAuditOperation::Install,
                    None,
                    None,
                    None,
                    error_code_from_runtime(&error),
                    options.allow_untrusted,
                );
                record_audit_best_effort(&paths, &mut audit, event);
                return Err(error);
            }
        };
        let now = options.now_unix_seconds.unwrap_or_else(unix_seconds);
        let mut limits = base_limits;
        limits.max_package_bytes = max_package_bytes;
        let store = match open_component_store(&paths, limits.clone()) {
            Ok(store) => store,
            Err(error) => {
                let event = audit_failure_event(
                    ComponentAuditOperation::Install,
                    None,
                    None,
                    None,
                    error_code_from_runtime(&error),
                    options.allow_untrusted,
                );
                record_audit_best_effort(&paths, &mut audit, event);
                return Err(error);
            }
        };
        let install_options = InstallOptions {
            verification: VerificationPolicy {
                limits,
                signature_policy: if options.allow_untrusted {
                    SignaturePolicy::Optional
                } else {
                    SignaturePolicy::Required
                },
                now_unix_seconds: now,
            },
            host_app_version,
            force: options.force,
        };
        match store.install(&package_bytes, Some(&trust), &install_options) {
            Ok(status) => {
                let restriction = restrict_component_tree(&paths.root);
                if let Err(error) = restriction {
                    let event = audit_failure_event(
                        ComponentAuditOperation::Install,
                        safe_audit_token(&status.component_id),
                        status
                            .current_manifest()
                            .map(|manifest| manifest.version.to_string()),
                        None,
                        error_code_from_runtime(&error),
                        options.allow_untrusted,
                    );
                    record_audit_best_effort(&paths, &mut audit, event);
                    return Err(error);
                }
                let view = status_view(status)?;
                let event = audit_success_event(
                    ComponentAuditOperation::Install,
                    Some(view.component_id.clone()),
                    view.current
                        .as_ref()
                        .map(|release| release.manifest.version.clone()),
                    None,
                    options.allow_untrusted,
                );
                append_audit_locked(&paths, &mut audit, event)?;
                Ok(ComponentInstallResult {
                    status: view,
                    untrusted_override: options.allow_untrusted,
                })
            }
            Err(error) => {
                let _ = restrict_component_tree(&paths.root);
                let event = audit_failure_event(
                    ComponentAuditOperation::Install,
                    None,
                    None,
                    None,
                    error.code().to_owned(),
                    options.allow_untrusted,
                );
                record_audit_best_effort(&paths, &mut audit, event);
                Err(component_runtime_error(error))
            }
        }
    }

    pub fn component_rollback_blocking(
        &self,
        component_id: &str,
    ) -> Result<ComponentStatusView, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let mut audit = read_audit_locked(&paths, &ComponentLimits::default())?;
        let store = open_component_store(&paths, ComponentLimits::default())?;
        match store.rollback(component_id) {
            Ok(status) => {
                restrict_component_tree(&paths.root)?;
                let view = status_view(status)?;
                let event = audit_success_event(
                    ComponentAuditOperation::Rollback,
                    Some(view.component_id.clone()),
                    view.current
                        .as_ref()
                        .map(|release| release.manifest.version.clone()),
                    None,
                    false,
                );
                append_audit_locked(&paths, &mut audit, event)?;
                Ok(view)
            }
            Err(error) => {
                let _ = restrict_component_tree(&paths.root);
                let event = audit_failure_event(
                    ComponentAuditOperation::Rollback,
                    safe_audit_token(component_id),
                    None,
                    None,
                    error.code().to_owned(),
                    false,
                );
                record_audit_best_effort(&paths, &mut audit, event);
                Err(component_runtime_error(error))
            }
        }
    }

    pub fn component_remove_blocking(
        &self,
        component_id: &str,
    ) -> Result<ComponentRemovalResult, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let mut audit = read_audit_locked(&paths, &ComponentLimits::default())?;
        let store = open_component_store(&paths, ComponentLimits::default())?;
        match store.remove(component_id) {
            Ok(removed) => {
                restrict_component_tree(&paths.root)?;
                let removed_current = removed
                    .removed_current
                    .as_ref()
                    .map(ComponentManifestInfo::from);
                let removed_previous = removed
                    .removed_previous
                    .as_ref()
                    .map(ComponentManifestInfo::from);
                let event = audit_success_event(
                    ComponentAuditOperation::Remove,
                    safe_audit_token(&removed.component_id),
                    removed
                        .removed_current
                        .as_ref()
                        .map(|manifest| manifest.version.to_string()),
                    None,
                    false,
                );
                append_audit_locked(&paths, &mut audit, event)?;
                Ok(ComponentRemovalResult {
                    component_id: removed.component_id,
                    removed: true,
                    removed_current,
                    removed_previous,
                    cleanup_pending: removed.cleanup_pending,
                })
            }
            Err(ComponentError::ComponentNotFound) => {
                restrict_component_tree(&paths.root)?;
                let event = audit_success_event(
                    ComponentAuditOperation::Remove,
                    safe_audit_token(component_id),
                    None,
                    None,
                    false,
                );
                append_audit_locked(&paths, &mut audit, event)?;
                Ok(ComponentRemovalResult {
                    component_id: component_id.to_owned(),
                    removed: false,
                    removed_current: None,
                    removed_previous: None,
                    cleanup_pending: false,
                })
            }
            Err(error) => {
                let _ = restrict_component_tree(&paths.root);
                let event = audit_failure_event(
                    ComponentAuditOperation::Remove,
                    safe_audit_token(component_id),
                    None,
                    None,
                    error.code().to_owned(),
                    false,
                );
                record_audit_best_effort(&paths, &mut audit, event);
                Err(component_runtime_error(error))
            }
        }
    }

    pub fn component_recover_blocking(&self) -> Result<ComponentRecoveryResult, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let mut audit = read_audit_locked(&paths, &ComponentLimits::default())?;
        let store = open_component_store(&paths, ComponentLimits::default())?;
        match store.recover() {
            Ok(report) => {
                restrict_component_tree(&paths.root)?;
                let event =
                    audit_success_event(ComponentAuditOperation::Recover, None, None, None, false);
                append_audit_locked(&paths, &mut audit, event)?;
                Ok(report.into())
            }
            Err(error) => {
                let _ = restrict_component_tree(&paths.root);
                let event = audit_failure_event(
                    ComponentAuditOperation::Recover,
                    None,
                    None,
                    None,
                    error.code().to_owned(),
                    false,
                );
                record_audit_best_effort(&paths, &mut audit, event);
                Err(component_runtime_error(error))
            }
        }
    }

    pub fn component_trust_store_blocking(&self) -> Result<ComponentTrustRegistry, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let limits = ComponentLimits::default();
        let trust = read_trust_store(Some(&paths), &limits)?;
        trust_registry(&trust, &limits)
    }

    /// Adds a public key encoded as 64 hexadecimal characters or standard
    /// base64. Private key material is never accepted.
    pub fn component_trust_add_blocking(
        &self,
        key_id: &str,
        public_key: &str,
        note: Option<&str>,
    ) -> Result<ComponentTrustRegistry, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let limits = ComponentLimits::default();
        let mut audit = read_audit_locked(&paths, &limits)?;
        let mut trust = match read_trust_store(Some(&paths), &limits) {
            Ok(trust) => trust,
            Err(error) => {
                record_trust_failure(
                    &paths,
                    &mut audit,
                    ComponentAuditOperation::TrustAdd,
                    key_id,
                    &error,
                );
                return Err(error);
            }
        };
        let public_key_encoding =
            if public_key.len() == 64 && public_key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                "hex"
            } else {
                "base64"
            };
        let wire = json!({
            "schema_version": COMPONENT_TRUST_SCHEMA_VERSION,
            "keys": [{
                "key_id": key_id,
                "public_key": public_key,
                "public_key_encoding": public_key_encoding,
                "note": note,
            }],
        });
        let wire_bytes = serde_json::to_vec(&wire)
            .map_err(|_| invalid_component_argument("TRUST_INVALID_JSON", "encode key"))?;
        let mut next = trust.clone();
        if let Err(error) = next.import_keys_json_with_limits(&wire_bytes, &limits) {
            let mapped = component_runtime_error(error.clone());
            record_trust_failure(
                &paths,
                &mut audit,
                ComponentAuditOperation::TrustAdd,
                key_id,
                &mapped,
            );
            return Err(mapped);
        }
        trust = next;
        if let Err(error) = persist_trust(&paths, &trust, &limits) {
            record_trust_failure(
                &paths,
                &mut audit,
                ComponentAuditOperation::TrustAdd,
                key_id,
                &error,
            );
            return Err(error);
        }
        let event = audit_success_event(
            ComponentAuditOperation::TrustAdd,
            None,
            None,
            safe_audit_token(key_id),
            false,
        );
        append_audit_locked(&paths, &mut audit, event)?;
        trust_registry(&trust, &limits)
    }

    /// Marks a key as permanently revoked. Repeating the same revocation is a
    /// successful no-op.
    pub fn component_trust_revoke_blocking(
        &self,
        key_id: &str,
        reason: Option<&str>,
    ) -> Result<ComponentTrustRegistry, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let limits = ComponentLimits::default();
        let mut audit = read_audit_locked(&paths, &limits)?;
        let trust = match read_trust_store(Some(&paths), &limits) {
            Ok(trust) => trust,
            Err(error) => {
                record_trust_failure(
                    &paths,
                    &mut audit,
                    ComponentAuditOperation::TrustRevoke,
                    key_id,
                    &error,
                );
                return Err(error);
            }
        };
        let now = unix_seconds();
        let mut next = trust.clone();
        let result = if trust.is_revoked(key_id) {
            TrustStore::new().revoke(key_id, now, reason, &limits)
        } else {
            next.revoke(key_id, now, reason, &limits)
        };
        if let Err(error) = result {
            let mapped = component_runtime_error(error);
            record_trust_failure(
                &paths,
                &mut audit,
                ComponentAuditOperation::TrustRevoke,
                key_id,
                &mapped,
            );
            return Err(mapped);
        }
        if !trust.is_revoked(key_id)
            && let Err(error) = persist_trust(&paths, &next, &limits)
        {
            record_trust_failure(
                &paths,
                &mut audit,
                ComponentAuditOperation::TrustRevoke,
                key_id,
                &error,
            );
            return Err(error);
        }
        let event = audit_success_event(
            ComponentAuditOperation::TrustRevoke,
            None,
            None,
            safe_audit_token(key_id),
            false,
        );
        append_audit_locked(&paths, &mut audit, event)?;
        trust_registry(&next, &limits)
    }

    /// Removes a key registry entry, including any revocation tombstone for
    /// that key. Repeating the removal is a successful no-op.
    pub fn component_trust_remove_blocking(
        &self,
        key_id: &str,
    ) -> Result<ComponentTrustRegistry, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let limits = ComponentLimits::default();
        let mut audit = read_audit_locked(&paths, &limits)?;
        let trust = match read_trust_store(Some(&paths), &limits) {
            Ok(trust) => trust,
            Err(error) => {
                record_trust_failure(
                    &paths,
                    &mut audit,
                    ComponentAuditOperation::TrustRemove,
                    key_id,
                    &error,
                );
                return Err(error);
            }
        };
        if let Err(error) = TrustStore::new().revoke(key_id, 0, None, &limits) {
            let mapped = component_runtime_error(error);
            record_trust_failure(
                &paths,
                &mut audit,
                ComponentAuditOperation::TrustRemove,
                key_id,
                &mapped,
            );
            return Err(mapped);
        }
        let exported = match trust.export_json() {
            Ok(bytes) => bytes,
            Err(error) => return Err(component_runtime_error(error)),
        };
        let mut value: Value = match serde_json::from_slice(&exported) {
            Ok(value) => value,
            Err(_) => {
                return Err(RuntimeError::Internal(
                    "TRUST_SERIALIZATION_FAILED: export trust registry".to_owned(),
                ));
            }
        };
        let removed_entries = remove_trust_entries(&mut value, key_id);
        let next = if removed_entries == 0 {
            trust
        } else {
            let bytes = match serde_json::to_vec(&value) {
                Ok(bytes) => bytes,
                Err(_) => {
                    return Err(RuntimeError::Internal(
                        "TRUST_SERIALIZATION_FAILED: rewrite trust registry".to_owned(),
                    ));
                }
            };
            match TrustStore::from_json_with_limits(&bytes, &limits) {
                Ok(trust) => {
                    if let Err(error) = persist_trust(&paths, &trust, &limits) {
                        record_trust_failure(
                            &paths,
                            &mut audit,
                            ComponentAuditOperation::TrustRemove,
                            key_id,
                            &error,
                        );
                        return Err(error);
                    }
                    trust
                }
                Err(error) => return Err(component_runtime_error(error)),
            }
        };
        let event = audit_success_event(
            ComponentAuditOperation::TrustRemove,
            None,
            None,
            safe_audit_token(key_id),
            false,
        );
        append_audit_locked(&paths, &mut audit, event)?;
        trust_registry(&next, &limits)
    }

    /// Merges a public-key/revocation JSON bundle into the current registry.
    /// Duplicate keys or revocations are rejected rather than overwritten.
    pub fn component_trust_import_blocking(
        &self,
        json: &str,
    ) -> Result<ComponentTrustRegistry, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let limits = ComponentLimits::default();
        let mut audit = read_audit_locked(&paths, &limits)?;
        let trust = match read_trust_store(Some(&paths), &limits) {
            Ok(trust) => trust,
            Err(error) => {
                record_trust_failure(
                    &paths,
                    &mut audit,
                    ComponentAuditOperation::TrustImport,
                    "",
                    &error,
                );
                return Err(error);
            }
        };
        let mut next = trust;
        if let Err(error) = next.import_json_with_limits(json.as_bytes(), &limits) {
            let mapped = component_runtime_error(error);
            record_trust_failure(
                &paths,
                &mut audit,
                ComponentAuditOperation::TrustImport,
                "",
                &mapped,
            );
            return Err(mapped);
        }
        if let Err(error) = persist_trust(&paths, &next, &limits) {
            record_trust_failure(
                &paths,
                &mut audit,
                ComponentAuditOperation::TrustImport,
                "",
                &error,
            );
            return Err(error);
        }
        let event = audit_success_event(
            ComponentAuditOperation::TrustImport,
            None,
            None,
            None,
            false,
        );
        append_audit_locked(&paths, &mut audit, event)?;
        trust_registry(&next, &limits)
    }

    /// Exports public keys and revocation metadata only.
    pub fn component_trust_export_blocking(&self) -> Result<String, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let limits = ComponentLimits::default();
        let trust = read_trust_store(Some(&paths), &limits)?;
        let exported = trust
            .export_json_pretty()
            .map_err(component_runtime_error)?;
        if exported.len() > limits.max_trust_bytes {
            return Err(component_runtime_error(ComponentError::InvalidTrustJson));
        }
        Ok(exported)
    }

    /// Returns up to the latest 512 audit events in chronological order.
    pub fn component_audit_blocking(&self) -> Result<Vec<ComponentAuditEvent>, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        read_audit_locked(&paths, &ComponentLimits::default())
    }

    /// Atomically writes an empty audit log and returns the previous event count.
    pub fn component_clear_audit_blocking(&self) -> Result<usize, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let limits = ComponentLimits::default();
        let cleared = read_audit_locked(&paths, &limits)
            .map(|events| events.len())
            .unwrap_or(0);
        let document = ComponentAuditDocument {
            schema_version: COMPONENT_AUDIT_SCHEMA_VERSION,
            events: Vec::new(),
        };
        let bytes = serde_json::to_vec(&document).map_err(|_| {
            RuntimeError::Internal("COMPONENT_AUDIT_SERIALIZE_FAILED: clear audit".to_owned())
        })?;
        atomic_write_private(
            &paths,
            COMPONENT_AUDIT_FILE_NAME,
            &bytes,
            COMPONENT_AUDIT_MAX_BYTES,
        )?;
        Ok(cleared)
    }

    /// Compares installed versions with the offline `components/index.json`.
    pub fn component_check_updates_blocking(
        &self,
    ) -> Result<Vec<ComponentUpdateCheck>, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let limits = ComponentLimits::default();
        let candidates = read_local_index(&paths, &limits)?;
        let statuses = list_component_statuses(&paths, limits)?;
        compare_updates(candidates, statuses)
    }

    /// Compares installed versions with a caller-provided manifest list without
    /// reading `index.json`, accessing the network, or installing anything.
    pub fn component_check_updates_for_manifests_blocking(
        &self,
        manifests: &[ComponentManifestInfo],
    ) -> Result<Vec<ComponentUpdateCheck>, RuntimeError> {
        let (paths, _lock) = self.begin_component_operation()?;
        let limits = ComponentLimits::default();
        let candidates = validate_manifest_list(manifests, &limits)?;
        let statuses = list_component_statuses(&paths, limits)?;
        compare_updates(candidates, statuses)
    }

    fn begin_component_operation(&self) -> Result<(ComponentPaths, File), RuntimeError> {
        self.repository()?;
        let paths = component_paths(&self.paths().data_dir, true)?.ok_or_else(|| {
            RuntimeError::Internal("COMPONENT_ROOT_MISSING: component root is missing".to_owned())
        })?;
        let lock = acquire_component_lock(&paths)?;
        restrict_component_tree(&paths.root)?;
        Ok((paths, lock))
    }
}

fn normalized_max_package_bytes(value: usize) -> usize {
    value.min(ComponentLimits::default().max_package_bytes)
}

fn component_paths(data_dir: &Path, create: bool) -> Result<Option<ComponentPaths>, RuntimeError> {
    let canonical_data_dir = fs::canonicalize(data_dir)
        .map_err(|error| RuntimeError::io("解析组件数据目录", data_dir, error))?;
    let data_metadata = fs::metadata(&canonical_data_dir)
        .map_err(|error| RuntimeError::io("检查组件数据目录", &canonical_data_dir, error))?;
    if !data_metadata.is_dir() {
        return Err(RuntimeError::invalid_path(
            data_dir,
            "组件数据目录不是普通目录",
        ));
    }
    let root = canonical_data_dir.join(COMPONENT_ROOT_DIRECTORY);
    match fs::symlink_metadata(&root) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(RuntimeError::invalid_path(&root, "组件根目录不是普通目录"));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !create => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            create_private_directory(&root)?;
        }
        Err(error) => {
            return Err(RuntimeError::io("检查组件根目录", &root, error));
        }
    }
    let canonical_root = fs::canonicalize(&root)
        .map_err(|error| RuntimeError::io("解析组件根目录", &root, error))?;
    if canonical_root != root || canonical_root.parent() != Some(canonical_data_dir.as_path()) {
        return Err(RuntimeError::invalid_path(
            &root,
            "组件根目录越出工作区数据目录",
        ));
    }
    if create {
        orbit_storage::restrict_private_path(&canonical_root, true)
            .map_err(|error| RuntimeError::io("限制组件根目录权限", &canonical_root, error))?;
    }
    Ok(Some(ComponentPaths {
        data_dir: canonical_data_dir,
        root: canonical_root,
    }))
}

fn create_private_directory(path: &Path) -> Result<(), RuntimeError> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(RuntimeError::io("创建组件根目录", path, error)),
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| RuntimeError::io("检查组件根目录", path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(path, "组件根目录不是普通目录"));
    }
    Ok(())
}

fn acquire_component_lock(paths: &ComponentPaths) -> Result<File, RuntimeError> {
    let lock_path = paths.root.join(COMPONENT_RUNTIME_LOCK_FILE_NAME);
    match fs::symlink_metadata(&lock_path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(RuntimeError::invalid_path(
                &lock_path,
                "组件运行锁不是普通文件",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(RuntimeError::io("检查组件运行锁", &lock_path, error)),
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options
        .open(&lock_path)
        .map_err(|error| RuntimeError::io("打开组件运行锁", &lock_path, error))?;
    let metadata = fs::symlink_metadata(&lock_path)
        .map_err(|error| RuntimeError::io("检查组件运行锁", &lock_path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(RuntimeError::invalid_path(
            &lock_path,
            "组件运行锁不是普通文件",
        ));
    }
    orbit_storage::restrict_private_path(&lock_path, false)
        .map_err(|error| RuntimeError::io("限制组件运行锁权限", &lock_path, error))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(component_lock_busy()),
        Err(TryLockError::Error(error)) => Err(RuntimeError::io("锁定组件仓库", &lock_path, error)),
    }
}

fn component_lock_busy() -> RuntimeError {
    RuntimeError::InvalidArgument(
        "COMPONENT_STORE_LOCK_BUSY: another component operation is in progress".to_owned(),
    )
}

fn restrict_component_tree(root: &Path) -> Result<(), RuntimeError> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let metadata = fs::symlink_metadata(&directory)
            .map_err(|error| RuntimeError::io("检查组件目录", &directory, error))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(RuntimeError::invalid_path(
                &directory,
                "组件树包含非普通目录",
            ));
        }
        orbit_storage::restrict_private_path(&directory, true)
            .map_err(|error| RuntimeError::io("限制组件目录权限", &directory, error))?;
        for entry in fs::read_dir(&directory)
            .map_err(|error| RuntimeError::io("读取组件目录", &directory, error))?
        {
            let entry =
                entry.map_err(|error| RuntimeError::io("读取组件目录项", &directory, error))?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| RuntimeError::io("检查组件路径", &path, error))?;
            if metadata.file_type().is_symlink() {
                return Err(RuntimeError::invalid_path(&path, "组件树不允许符号链接"));
            }
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                orbit_storage::restrict_private_path(&path, false)
                    .map_err(|error| RuntimeError::io("限制组件文件权限", &path, error))?;
            } else {
                return Err(RuntimeError::invalid_path(&path, "组件树包含特殊文件"));
            }
        }
    }
    Ok(())
}

fn open_component_store(
    paths: &ComponentPaths,
    limits: ComponentLimits,
) -> Result<ComponentStore, RuntimeError> {
    let store = ComponentStore::open_with_limits(&paths.data_dir, limits)
        .map_err(component_runtime_error)?;
    if store.data_dir() != paths.data_dir || store.root() != paths.root {
        return Err(RuntimeError::Internal(
            "STORE_UNSAFE_PATH: component store root changed".to_owned(),
        ));
    }
    Ok(store)
}

fn complete_store_result<T>(
    result: Result<T, ComponentError>,
    paths: &ComponentPaths,
) -> Result<T, RuntimeError> {
    let restriction = restrict_component_tree(&paths.root);
    match result {
        Ok(value) => {
            restriction?;
            Ok(value)
        }
        Err(error) => {
            let mapped = component_runtime_error(error);
            let _ = restriction;
            Err(mapped)
        }
    }
}

fn list_component_statuses(
    paths: &ComponentPaths,
    limits: ComponentLimits,
) -> Result<Vec<ComponentStatus>, RuntimeError> {
    let store = open_component_store(paths, limits)?;
    complete_store_result(store.list(), paths)
}

fn status_view(status: ComponentStatus) -> Result<ComponentStatusView, RuntimeError> {
    let current = status
        .current
        .as_ref()
        .map(installed_release_view)
        .transpose()?;
    let previous = status
        .previous
        .as_ref()
        .map(installed_release_view)
        .transpose()?;
    let name = current
        .as_ref()
        .map(|release| release.manifest.name.clone());
    Ok(ComponentStatusView {
        component_id: status.component_id,
        name,
        rollback_available: current.is_some() && previous.is_some(),
        current,
        previous,
    })
}

fn installed_release_view(
    release: &orbit_components::InstalledRelease,
) -> Result<ComponentInstalledRelease, RuntimeError> {
    Ok(ComponentInstalledRelease {
        generation: release.generation.clone(),
        installed_at: release.installed_at,
        manifest: ComponentManifestInfo::from(&release.manifest),
        manifest_digest: manifest_digest(&release.manifest)?,
    })
}

fn manifest_digest(manifest: &Manifest) -> Result<String, RuntimeError> {
    let bytes = manifest.to_json().map_err(component_runtime_error)?;
    Ok(encode_hex(&Sha256::digest(bytes)))
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(HEX[usize::from(byte >> 4)] as char);
        encoded.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    encoded
}

fn invalid_validation_report(
    error: &ComponentError,
    package_size_bytes: u64,
    signature_required: bool,
) -> ComponentValidationReport {
    ComponentValidationReport {
        valid: false,
        signature_required,
        signature_verified: false,
        signature: None,
        manifest: None,
        manifest_digest: None,
        file_count: 0,
        total_uncompressed_bytes: 0,
        package_size_bytes,
        error_code: Some(error.code().to_owned()),
        error_message: Some(error.to_string()),
    }
}

fn load_package_source<'a>(
    source: ComponentPackageSource<'a>,
    max_package_bytes: usize,
) -> Result<PackageRead<'a>, RuntimeError> {
    match source {
        ComponentPackageSource::Bytes(bytes) => {
            if bytes.len() > max_package_bytes {
                Ok(PackageRead::TooLarge {
                    size: bytes.len() as u64,
                })
            } else {
                Ok(PackageRead::Borrowed(bytes))
            }
        }
        ComponentPackageSource::Path(path) => read_package_path(path, max_package_bytes),
    }
}

fn read_package_path(
    path: &Path,
    max_package_bytes: usize,
) -> Result<PackageRead<'static>, RuntimeError> {
    if !path.is_absolute() {
        return Err(RuntimeError::invalid_path(path, "组件包路径必须是绝对路径"));
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(RuntimeError::invalid_path(path, "组件包文件不存在"));
        }
        Err(error) => return Err(RuntimeError::io("检查组件包文件", path, error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(RuntimeError::invalid_path(path, "组件包路径不允许符号链接"));
    }
    if !metadata.is_file() {
        return Err(RuntimeError::invalid_path(path, "组件包不是普通文件"));
    }
    if metadata.len() > max_package_bytes as u64 {
        return Ok(PackageRead::TooLarge {
            size: metadata.len(),
        });
    }
    let canonical =
        fs::canonicalize(path).map_err(|error| RuntimeError::io("解析组件包路径", path, error))?;
    let canonical_metadata = fs::metadata(&canonical)
        .map_err(|error| RuntimeError::io("检查组件包文件", &canonical, error))?;
    if !canonical_metadata.is_file() {
        return Err(RuntimeError::invalid_path(&canonical, "组件包不是普通文件"));
    }
    let file = File::open(&canonical)
        .map_err(|error| RuntimeError::io("打开组件包文件", &canonical, error))?;
    let limit = (max_package_bytes as u64).saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| RuntimeError::io("读取组件包文件", &canonical, error))?;
    if bytes.len() > max_package_bytes {
        return Ok(PackageRead::TooLarge {
            size: bytes.len() as u64,
        });
    }
    Ok(PackageRead::Owned(bytes))
}

fn resolve_host_app_version(
    options: &ComponentInstallOptions,
    limits: &ComponentLimits,
) -> Result<Version, RuntimeError> {
    let value = options
        .host_app_version
        .as_deref()
        .unwrap_or(env!("CARGO_PKG_VERSION"));
    Version::parse_with_limit(value, limits.max_version_bytes)
        .map_err(|_| invalid_component_argument("MANIFEST_INVALID_VERSION", "宿主应用版本无效"))
}

fn read_root_file(
    root: &Path,
    name: &str,
    max_bytes: usize,
    action: &'static str,
) -> Result<RootFileRead, RuntimeError> {
    let path = root.join(name);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RootFileRead::Missing);
        }
        Err(error) => return Err(RuntimeError::io(action, &path, error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(RuntimeError::invalid_path(
            &path,
            "组件数据文件不允许符号链接",
        ));
    }
    if !metadata.is_file() {
        return Err(RuntimeError::invalid_path(
            &path,
            "组件数据路径不是普通文件",
        ));
    }
    if metadata.len() > max_bytes as u64 {
        return Ok(RootFileRead::TooLarge);
    }
    let canonical =
        fs::canonicalize(&path).map_err(|error| RuntimeError::io(action, &path, error))?;
    if canonical != path || !canonical.starts_with(root) {
        return Err(RuntimeError::invalid_path(
            &path,
            "组件数据路径越出组件根目录",
        ));
    }
    let file = File::open(&canonical).map_err(|error| RuntimeError::io(action, &path, error))?;
    let limit = (max_bytes as u64).saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| RuntimeError::io(action, &path, error))?;
    if bytes.len() > max_bytes {
        return Ok(RootFileRead::TooLarge);
    }
    Ok(RootFileRead::Bytes(bytes))
}

fn read_trust_store(
    paths: Option<&ComponentPaths>,
    limits: &ComponentLimits,
) -> Result<TrustStore, RuntimeError> {
    let Some(paths) = paths else {
        return Ok(TrustStore::new());
    };
    match read_root_file(
        &paths.root,
        COMPONENT_TRUST_FILE_NAME,
        limits.max_trust_bytes,
        "读取组件信任注册表",
    )? {
        RootFileRead::Missing => Ok(TrustStore::new()),
        RootFileRead::TooLarge => Err(component_runtime_error(ComponentError::InvalidTrustJson)),
        RootFileRead::Bytes(bytes) => {
            TrustStore::from_json_with_limits(&bytes, limits).map_err(component_runtime_error)
        }
    }
}

fn persist_trust(
    paths: &ComponentPaths,
    trust: &TrustStore,
    limits: &ComponentLimits,
) -> Result<(), RuntimeError> {
    let bytes = trust
        .export_json_pretty()
        .map_err(component_runtime_error)?;
    if bytes.len() > limits.max_trust_bytes {
        return Err(component_runtime_error(ComponentError::InvalidTrustJson));
    }
    atomic_write_private(
        paths,
        COMPONENT_TRUST_FILE_NAME,
        bytes.as_bytes(),
        limits.max_trust_bytes,
    )
}

fn trust_registry(
    trust: &TrustStore,
    limits: &ComponentLimits,
) -> Result<ComponentTrustRegistry, RuntimeError> {
    let bytes = trust.export_json().map_err(component_runtime_error)?;
    if bytes.len() > limits.max_trust_bytes {
        return Err(component_runtime_error(ComponentError::InvalidTrustJson));
    }
    let registry: ComponentTrustRegistry = serde_json::from_slice(&bytes).map_err(|_| {
        RuntimeError::InvalidArgument(
            "TRUST_INVALID_JSON: trust registry snapshot is invalid".to_owned(),
        )
    })?;
    if registry.schema_version != COMPONENT_TRUST_SCHEMA_VERSION {
        return Err(RuntimeError::InvalidArgument(
            "TRUST_UNSUPPORTED_SCHEMA: trust registry schema is unsupported".to_owned(),
        ));
    }
    Ok(registry)
}

fn remove_trust_entries(value: &mut Value, key_id: &str) -> usize {
    let mut removed = 0;
    for field in ["keys", "revocations"] {
        if let Some(entries) = value.get_mut(field).and_then(Value::as_array_mut) {
            let previous_length = entries.len();
            entries.retain(|entry| entry.get("key_id").and_then(Value::as_str) != Some(key_id));
            removed += previous_length - entries.len();
        }
    }
    removed
}

fn read_audit_locked(
    paths: &ComponentPaths,
    _limits: &ComponentLimits,
) -> Result<Vec<ComponentAuditEvent>, RuntimeError> {
    let bytes = match read_root_file(
        &paths.root,
        COMPONENT_AUDIT_FILE_NAME,
        COMPONENT_AUDIT_MAX_BYTES,
        "读取组件审计日志",
    )? {
        RootFileRead::Missing => return Ok(Vec::new()),
        RootFileRead::TooLarge => {
            return Err(RuntimeError::InvalidArgument(
                "COMPONENT_AUDIT_TOO_LARGE: audit log exceeds the size limit".to_owned(),
            ));
        }
        RootFileRead::Bytes(bytes) => bytes,
    };
    let document: ComponentAuditDocument = serde_json::from_slice(&bytes).map_err(|_| {
        RuntimeError::InvalidArgument(
            "COMPONENT_AUDIT_INVALID_JSON: audit log JSON is invalid".to_owned(),
        )
    })?;
    if document.schema_version != COMPONENT_AUDIT_SCHEMA_VERSION {
        return Err(RuntimeError::InvalidArgument(
            "COMPONENT_AUDIT_UNSUPPORTED_SCHEMA: audit log schema is unsupported".to_owned(),
        ));
    }
    if document.events.len() > COMPONENT_AUDIT_MAX_ENTRIES
        || document
            .events
            .iter()
            .any(|event| !valid_audit_event(event))
    {
        return Err(RuntimeError::InvalidArgument(
            "COMPONENT_AUDIT_INVALID_JSON: audit log contains invalid events".to_owned(),
        ));
    }
    Ok(document.events)
}

fn valid_audit_event(event: &ComponentAuditEvent) -> bool {
    if event
        .component_id
        .as_deref()
        .is_some_and(|value| safe_audit_token(value).is_none())
    {
        return false;
    }
    if event
        .key_id
        .as_deref()
        .is_some_and(|value| safe_audit_token(value).is_none())
    {
        return false;
    }
    if event
        .version
        .as_deref()
        .is_some_and(|version| Version::parse(version).is_err())
    {
        return false;
    }
    event.error_code.as_deref().is_none_or(valid_error_code)
}

fn valid_error_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn append_audit_locked(
    paths: &ComponentPaths,
    events: &mut Vec<ComponentAuditEvent>,
    event: ComponentAuditEvent,
) -> Result<(), RuntimeError> {
    let mut next = events.clone();
    next.push(event);
    if next.len() > COMPONENT_AUDIT_MAX_ENTRIES {
        let excess = next.len() - COMPONENT_AUDIT_MAX_ENTRIES;
        next.drain(..excess);
    }
    let document = ComponentAuditDocument {
        schema_version: COMPONENT_AUDIT_SCHEMA_VERSION,
        events: next.clone(),
    };
    let bytes = serde_json::to_vec(&document).map_err(|_| {
        RuntimeError::Internal("COMPONENT_AUDIT_SERIALIZE_FAILED: encode audit log".to_owned())
    })?;
    if bytes.len() > COMPONENT_AUDIT_MAX_BYTES {
        return Err(RuntimeError::InvalidArgument(
            "COMPONENT_AUDIT_TOO_LARGE: audit log exceeds the size limit".to_owned(),
        ));
    }
    atomic_write_private(
        paths,
        COMPONENT_AUDIT_FILE_NAME,
        &bytes,
        COMPONENT_AUDIT_MAX_BYTES,
    )?;
    *events = next;
    Ok(())
}

fn record_audit_best_effort(
    paths: &ComponentPaths,
    events: &mut Vec<ComponentAuditEvent>,
    event: ComponentAuditEvent,
) {
    let _ = append_audit_locked(paths, events, event);
}

fn audit_event(
    operation: ComponentAuditOperation,
    outcome: ComponentAuditOutcome,
    component_id: Option<String>,
    version: Option<String>,
    key_id: Option<String>,
    error_code: Option<String>,
    untrusted_override: bool,
) -> ComponentAuditEvent {
    ComponentAuditEvent {
        timestamp: unix_seconds(),
        operation,
        outcome,
        component_id: component_id.and_then(|value| safe_audit_token(&value)),
        version: version.and_then(|value| Version::parse(&value).ok().map(|_| value)),
        key_id: key_id.and_then(|value| safe_audit_token(&value)),
        error_code,
        untrusted_override,
    }
}

fn audit_success_event(
    operation: ComponentAuditOperation,
    component_id: Option<String>,
    version: Option<String>,
    key_id: Option<String>,
    untrusted_override: bool,
) -> ComponentAuditEvent {
    audit_event(
        operation,
        ComponentAuditOutcome::Success,
        component_id,
        version,
        key_id,
        None,
        untrusted_override,
    )
}

fn audit_failure_event(
    operation: ComponentAuditOperation,
    component_id: Option<String>,
    version: Option<String>,
    key_id: Option<String>,
    error_code: String,
    untrusted_override: bool,
) -> ComponentAuditEvent {
    let error_code = Some(error_code)
        .filter(|code| valid_error_code(code))
        .or_else(|| Some("COMPONENT_ERROR".to_owned()));
    audit_event(
        operation,
        ComponentAuditOutcome::Failure,
        component_id,
        version,
        key_id,
        error_code,
        untrusted_override,
    )
}

fn record_trust_failure(
    paths: &ComponentPaths,
    events: &mut Vec<ComponentAuditEvent>,
    operation: ComponentAuditOperation,
    key_id: &str,
    error: &RuntimeError,
) {
    let event = audit_failure_event(
        operation,
        None,
        None,
        safe_audit_token(key_id),
        error_code_from_runtime(error),
        false,
    );
    record_audit_best_effort(paths, events, event);
}

fn safe_audit_token(value: &str) -> Option<String> {
    let mut bytes = value.bytes();
    let first = bytes.next()?;
    if value.len() > 128
        || !first.is_ascii_alphanumeric()
        || !bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        || value.ends_with('.')
    {
        return None;
    }
    Some(value.to_owned())
}

fn error_code_from_runtime(error: &RuntimeError) -> String {
    error
        .component_code()
        .unwrap_or("COMPONENT_ERROR")
        .to_owned()
}

fn atomic_write_private(
    paths: &ComponentPaths,
    name: &str,
    bytes: &[u8],
    max_bytes: usize,
) -> Result<(), RuntimeError> {
    if bytes.len() > max_bytes {
        return Err(RuntimeError::InvalidArgument(
            "COMPONENT_FILE_TOO_LARGE: component data exceeds the size limit".to_owned(),
        ));
    }
    let target = paths.root.join(name);
    match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(RuntimeError::invalid_path(
                &target,
                "组件数据目标不是普通文件",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(RuntimeError::io("检查组件数据目标", &target, error)),
    }
    let counter = TEMPORARY_FILE_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temporary = paths.root.join(format!(
        ".{name}.tmp-{}-{counter}-{nanos}",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let result = (|| -> Result<(), RuntimeError> {
        let mut file = options
            .open(&temporary)
            .map_err(|error| RuntimeError::io("创建组件临时文件", &temporary, error))?;
        orbit_storage::restrict_private_path(&temporary, false)
            .map_err(|error| RuntimeError::io("限制组件临时文件权限", &temporary, error))?;
        file.write_all(bytes)
            .map_err(|error| RuntimeError::io("写入组件临时文件", &temporary, error))?;
        file.sync_all()
            .map_err(|error| RuntimeError::io("同步组件临时文件", &temporary, error))?;
        drop(file);
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(RuntimeError::invalid_path(
                    &target,
                    "组件数据目标不是普通文件",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(RuntimeError::io("检查组件数据目标", &target, error)),
        }
        fs::rename(&temporary, &target)
            .map_err(|error| RuntimeError::io("提交组件数据文件", &target, error))?;
        orbit_storage::restrict_private_path(&target, false)
            .map_err(|error| RuntimeError::io("限制组件数据文件权限", &target, error))?;
        let _ = File::open(&paths.root).and_then(|directory| directory.sync_all());
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn read_local_index(
    paths: &ComponentPaths,
    limits: &ComponentLimits,
) -> Result<Vec<UpdateCandidate>, RuntimeError> {
    let bytes = match read_root_file(
        &paths.root,
        COMPONENT_INDEX_FILE_NAME,
        COMPONENT_INDEX_MAX_BYTES,
        "读取组件更新索引",
    )? {
        RootFileRead::Missing => {
            return Err(RuntimeError::InvalidArgument(
                "COMPONENT_INDEX_NOT_FOUND: local component update index is missing".to_owned(),
            ));
        }
        RootFileRead::TooLarge => {
            return Err(RuntimeError::InvalidArgument(
                "COMPONENT_INDEX_TOO_LARGE: local component update index exceeds the size limit"
                    .to_owned(),
            ));
        }
        RootFileRead::Bytes(bytes) => bytes,
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
        RuntimeError::InvalidArgument(
            "COMPONENT_INDEX_INVALID_JSON: local component update index JSON is invalid".to_owned(),
        )
    })?;
    let entries = match value {
        Value::Array(entries) => entries,
        Value::Object(object) => {
            if let Some(schema_version) = object.get("schema_version") {
                let schema_version = schema_version.as_u64().ok_or_else(|| {
                    RuntimeError::InvalidArgument(
                        "COMPONENT_INDEX_INVALID_JSON: schema_version must be an integer"
                            .to_owned(),
                    )
                })?;
                if schema_version != u64::from(COMPONENT_INDEX_SCHEMA_VERSION) {
                    return Err(RuntimeError::InvalidArgument(
                        "COMPONENT_INDEX_UNSUPPORTED_SCHEMA: local component update index schema is unsupported"
                            .to_owned(),
                    ));
                }
            }
            match (object.get("components"), object.get("manifests")) {
                (Some(Value::Array(entries)), None) | (None, Some(Value::Array(entries))) => {
                    entries.clone()
                }
                _ => {
                    return Err(RuntimeError::InvalidArgument(
                        "COMPONENT_INDEX_INVALID_JSON: index must contain exactly one component array"
                            .to_owned(),
                    ));
                }
            }
        }
        _ => {
            return Err(RuntimeError::InvalidArgument(
                "COMPONENT_INDEX_INVALID_JSON: index must be an array or object".to_owned(),
            ));
        }
    };
    if entries.len() > limits.max_entries {
        return Err(RuntimeError::InvalidArgument(
            "COMPONENT_INDEX_TOO_MANY_ENTRIES: local component update index has too many entries"
                .to_owned(),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut candidates = Vec::with_capacity(entries.len());
    for entry in entries {
        let object = entry.as_object().ok_or_else(|| {
            RuntimeError::InvalidArgument(
                "COMPONENT_INDEX_INVALID_JSON: index entry must be an object".to_owned(),
            )
        })?;
        let id = match (
            object.get("id").and_then(Value::as_str),
            object.get("component_id").and_then(Value::as_str),
        ) {
            (Some(id), None) | (None, Some(id)) => id,
            (Some(left), Some(right)) if left == right => left,
            _ => {
                return Err(RuntimeError::InvalidArgument(
                    "COMPONENT_INDEX_INVALID_ID: index entry identifier is invalid".to_owned(),
                ));
            }
        };
        orbit_components::validate_component_id(id, limits.max_component_id_bytes).map_err(
            |_| {
                RuntimeError::InvalidArgument(
                    "COMPONENT_INDEX_INVALID_ID: index entry identifier is invalid".to_owned(),
                )
            },
        )?;
        if !seen.insert(id.to_owned()) {
            return Err(RuntimeError::InvalidArgument(
                "COMPONENT_INDEX_DUPLICATE_ID: index contains a duplicate component".to_owned(),
            ));
        }
        let version_text = object
            .get("version")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                RuntimeError::InvalidArgument(
                    "COMPONENT_INDEX_INVALID_VERSION: index entry version is invalid".to_owned(),
                )
            })?;
        let version =
            Version::parse_with_limit(version_text, limits.max_version_bytes).map_err(|_| {
                RuntimeError::InvalidArgument(
                    "COMPONENT_INDEX_INVALID_VERSION: index entry version is invalid".to_owned(),
                )
            })?;
        let name = object
            .get("name")
            .map(|value| {
                value.as_str().ok_or_else(|| {
                    RuntimeError::InvalidArgument(
                        "COMPONENT_INDEX_INVALID_NAME: index entry name is invalid".to_owned(),
                    )
                })
            })
            .transpose()?;
        if let Some(name) = name
            && (name.trim().is_empty()
                || name.len() > limits.max_name_bytes
                || name.chars().any(char::is_control))
        {
            return Err(RuntimeError::InvalidArgument(
                "COMPONENT_INDEX_INVALID_NAME: index entry name is invalid".to_owned(),
            ));
        }
        candidates.push(UpdateCandidate {
            component_id: id.to_owned(),
            name: name.map(str::to_owned),
            version,
        });
    }
    Ok(candidates)
}

fn validate_manifest_list(
    manifests: &[ComponentManifestInfo],
    limits: &ComponentLimits,
) -> Result<Vec<UpdateCandidate>, RuntimeError> {
    if manifests.len() > limits.max_entries {
        return Err(RuntimeError::InvalidArgument(
            "COMPONENT_INDEX_TOO_MANY_ENTRIES: manifest list has too many entries".to_owned(),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut candidates = Vec::with_capacity(manifests.len());
    for info in manifests {
        let manifest = manifest_from_info(info, limits)?;
        if !seen.insert(manifest.id.clone()) {
            return Err(RuntimeError::InvalidArgument(
                "COMPONENT_INDEX_DUPLICATE_ID: manifest list contains a duplicate component"
                    .to_owned(),
            ));
        }
        candidates.push(UpdateCandidate {
            component_id: manifest.id,
            name: Some(manifest.name),
            version: manifest.version,
        });
    }
    Ok(candidates)
}

fn manifest_from_info(
    info: &ComponentManifestInfo,
    limits: &ComponentLimits,
) -> Result<Manifest, RuntimeError> {
    let version =
        Version::parse_with_limit(&info.version, limits.max_version_bytes).map_err(|_| {
            RuntimeError::InvalidArgument(
                "COMPONENT_INDEX_INVALID_MANIFEST: component version is invalid".to_owned(),
            )
        })?;
    let min_app_version =
        Version::parse_with_limit(&info.min_app_version, limits.max_version_bytes).map_err(
            |_| {
                RuntimeError::InvalidArgument(
                    "COMPONENT_INDEX_INVALID_MANIFEST: minimum app version is invalid".to_owned(),
                )
            },
        )?;
    let manifest = Manifest {
        schema_version: info.schema_version,
        id: info.id.clone(),
        name: info.name.clone(),
        version,
        min_app_version,
        entry: info.entry.clone(),
        description: info.description.clone(),
        files: info
            .files
            .iter()
            .map(|file| ManifestFile {
                path: file.path.clone(),
                size: file.size,
                sha256: file.sha256.clone(),
            })
            .collect(),
    };
    manifest.validate_with_limits(limits).map_err(|error| {
        invalid_component_argument(
            "COMPONENT_INDEX_INVALID_MANIFEST",
            format!("{}: {error}", error.code()),
        )
    })?;
    Ok(manifest)
}

fn compare_updates(
    candidates: Vec<UpdateCandidate>,
    statuses: Vec<ComponentStatus>,
) -> Result<Vec<ComponentUpdateCheck>, RuntimeError> {
    let installed = statuses
        .into_iter()
        .filter_map(|status| {
            status.current.map(|release| {
                (
                    status.component_id,
                    (release.manifest.version, release.manifest.name),
                )
            })
        })
        .collect::<BTreeMap<_, _>>();
    let mut checks = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let (installed_version, installed_name) =
            installed.get(&candidate.component_id).cloned().unzip();
        let status = match &installed_version {
            None => ComponentUpdateStatus::UnknownComponent,
            Some(current) => match candidate.version.cmp(current) {
                CmpOrdering::Greater => ComponentUpdateStatus::UpdateAvailable,
                CmpOrdering::Equal => ComponentUpdateStatus::UpToDate,
                CmpOrdering::Less => ComponentUpdateStatus::DowngradeRejected,
            },
        };
        checks.push(ComponentUpdateCheck {
            component_id: candidate.component_id,
            name: candidate.name.or(installed_name),
            installed_version: installed_version.map(|version| version.to_string()),
            candidate_version: candidate.version.to_string(),
            status,
        });
    }
    checks.sort_by(|left, right| left.component_id.cmp(&right.component_id));
    Ok(checks)
}

fn component_runtime_error(error: ComponentError) -> RuntimeError {
    let code = error.code();
    match error {
        ComponentError::LockBusy => component_lock_busy(),
        ComponentError::Io(kind) => {
            RuntimeError::Internal(format!("{code}: component storage I/O failed ({kind:?})"))
        }
        ComponentError::UnsafeStorePath => {
            RuntimeError::Internal(format!("{code}: component storage path is unsafe"))
        }
        ComponentError::InvalidComponentState => {
            RuntimeError::Internal(format!("{code}: component metadata is invalid"))
        }
        ComponentError::UnsupportedStateSchema => {
            RuntimeError::Internal(format!("{code}: component metadata schema is unsupported"))
        }
        ComponentError::SerializationFailed => {
            RuntimeError::Internal(format!("{code}: component serialization failed"))
        }
        other => RuntimeError::InvalidArgument(format!("{code}: {other}")),
    }
}

fn invalid_component_argument(code: &str, detail: impl fmt::Display) -> RuntimeError {
    RuntimeError::InvalidArgument(format!("{code}: {detail}"))
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn is_false(value: &bool) -> bool {
    !*value
}

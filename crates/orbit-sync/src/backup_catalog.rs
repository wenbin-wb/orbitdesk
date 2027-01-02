use std::fs;
use std::io::Read as _;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::backup::MAX_BACKUP_BYTES;
use crate::native_backup::validate_native_backup;

const BACKUP_EXTENSION: &str = "orbitbackup";
const MAX_CATALOG_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupRetentionPolicy {
    pub max_count: usize,
    pub max_total_bytes: u64,
    pub max_age_days: u32,
}

impl Default for BackupRetentionPolicy {
    fn default() -> Self {
        Self {
            max_count: 20,
            max_total_bytes: 4 * 1024 * 1024 * 1024,
            max_age_days: 90,
        }
    }
}

impl BackupRetentionPolicy {
    pub fn validate(&self) -> Result<(), BackupCatalogError> {
        if self.max_count == 0 || self.max_count > MAX_CATALOG_ENTRIES {
            return Err(BackupCatalogError::InvalidPolicy(format!(
                "max backup count must be between 1 and {MAX_CATALOG_ENTRIES}"
            )));
        }
        if self.max_total_bytes < 1024 {
            return Err(BackupCatalogError::InvalidPolicy(
                "max backup bytes must be at least 1024".to_owned(),
            ));
        }
        if self.max_age_days == 0 || self.max_age_days > 3650 {
            return Err(BackupCatalogError::InvalidPolicy(
                "max backup age must be between 1 and 3650 days".to_owned(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ManagedBackupValidation {
    #[default]
    Unchecked,
    Valid {
        sha256: String,
        integrity_verified: bool,
    },
    Invalid {
        reason: String,
    },
}

impl ManagedBackupValidation {
    pub fn is_valid(&self) -> bool {
        matches!(self, Self::Valid { .. })
    }

    pub fn failure_reason(&self) -> Option<&str> {
        match self {
            Self::Invalid { reason } => Some(reason),
            Self::Unchecked | Self::Valid { .. } => None,
        }
    }

    pub fn status_label(&self) -> &'static str {
        match self {
            Self::Unchecked => "待校验",
            Self::Valid {
                integrity_verified: true,
                ..
            } => "完整性校验通过",
            Self::Valid {
                integrity_verified: false,
                ..
            } => "结构有效（旧版无外层哈希）",
            Self::Invalid { .. } => "校验失败",
        }
    }

    pub fn sha256(&self) -> Option<&str> {
        match self {
            Self::Valid { sha256, .. } => Some(sha256),
            Self::Unchecked | Self::Invalid { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedBackupFile {
    pub name: String,
    pub size_bytes: u64,
    pub modified_ms: i64,
    #[serde(default)]
    pub validation: ManagedBackupValidation,
}

impl ManagedBackupFile {
    pub fn validated(mut self, sha256: impl Into<String>, integrity_verified: bool) -> Self {
        self.validation = ManagedBackupValidation::Valid {
            sha256: sha256.into(),
            integrity_verified,
        };
        self
    }

    pub fn invalid(mut self, reason: impl Into<String>) -> Self {
        self.validation = ManagedBackupValidation::Invalid {
            reason: reason.into(),
        };
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackupPruneReport {
    pub removed: Vec<String>,
    pub removed_bytes: u64,
    pub failed: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum BackupCatalogError {
    #[error("invalid backup retention policy: {0}")]
    InvalidPolicy(String),
    #[error("backup directory is unsafe: {0}")]
    UnsafeDirectory(String),
    #[error("backup catalog I/O failed: {0}")]
    Io(#[from] std::io::Error),
}

pub fn suggested_backup_name(now_ms: i64) -> String {
    format!("orbitdesk-backup-{now_ms}.{BACKUP_EXTENSION}")
}

pub fn current_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

pub fn validate_managed_backup_file(path: &Path) -> ManagedBackupValidation {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return ManagedBackupValidation::Invalid {
                reason: "备份文件已缺失".to_owned(),
            };
        }
        Err(_) => {
            return ManagedBackupValidation::Invalid {
                reason: "无法读取备份文件元数据".to_owned(),
            };
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return ManagedBackupValidation::Invalid {
            reason: "备份路径不是普通文件".to_owned(),
        };
    }
    if metadata.len() == 0 {
        return ManagedBackupValidation::Invalid {
            reason: "备份文件为空".to_owned(),
        };
    }
    if metadata.len() > MAX_BACKUP_BYTES as u64 {
        return ManagedBackupValidation::Invalid {
            reason: "备份文件超过安全上限".to_owned(),
        };
    }
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return ManagedBackupValidation::Invalid {
                reason: "备份文件已缺失".to_owned(),
            };
        }
        Err(_) => {
            return ManagedBackupValidation::Invalid {
                reason: "无法读取备份文件".to_owned(),
            };
        }
    };
    let mut bytes = Vec::new();
    if file
        .by_ref()
        .take(MAX_BACKUP_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return ManagedBackupValidation::Invalid {
            reason: "无法读取备份文件".to_owned(),
        };
    }
    if bytes.len() > MAX_BACKUP_BYTES {
        return ManagedBackupValidation::Invalid {
            reason: "备份文件超过安全上限".to_owned(),
        };
    }
    match validate_native_backup(&bytes) {
        Ok(inspection) => ManagedBackupValidation::Valid {
            sha256: inspection.sha256,
            integrity_verified: inspection.integrity_verified,
        },
        Err(error) => ManagedBackupValidation::Invalid {
            reason: error.to_string(),
        },
    }
}

pub fn list_managed_backups(
    directory: &Path,
) -> Result<Vec<ManagedBackupFile>, BackupCatalogError> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(BackupCatalogError::UnsafeDirectory(
            "backup directory must be a real directory".to_owned(),
        ));
    }
    let mut backups = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if backups.len() >= MAX_CATALOG_ENTRIES {
            return Err(BackupCatalogError::InvalidPolicy(format!(
                "backup catalog exceeds {MAX_CATALOG_ENTRIES} entries"
            )));
        }
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some(BACKUP_EXTENSION) {
            continue;
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let modified_ms = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|duration| i64::try_from(duration.as_millis()).ok())
            .unwrap_or(0);
        backups.push(ManagedBackupFile {
            name: name.to_owned(),
            size_bytes: metadata.len(),
            modified_ms,
            validation: validate_managed_backup_file(&path),
        });
    }
    backups.sort_by(|left, right| {
        right
            .modified_ms
            .cmp(&left.modified_ms)
            .then_with(|| right.name.cmp(&left.name))
    });
    Ok(backups)
}

pub fn plan_backup_retention(
    backups: &[ManagedBackupFile],
    policy: BackupRetentionPolicy,
    now_ms: i64,
) -> Result<Vec<String>, BackupCatalogError> {
    policy.validate()?;
    if backups.len() <= 1 {
        return Ok(Vec::new());
    }
    let age_limit_ms = i64::from(policy.max_age_days)
        .saturating_mul(24)
        .saturating_mul(60)
        .saturating_mul(60)
        .saturating_mul(1_000);
    let mut retained_bytes = 0_u64;
    let mut remove = Vec::new();
    for (index, backup) in backups.iter().enumerate() {
        if index == 0 {
            retained_bytes = backup.size_bytes;
            continue;
        }
        let expired = now_ms.saturating_sub(backup.modified_ms) > age_limit_ms;
        let over_count = index >= policy.max_count;
        let over_capacity =
            retained_bytes.saturating_add(backup.size_bytes) > policy.max_total_bytes;
        if expired || over_count || over_capacity {
            remove.push(backup.name.clone());
        } else {
            retained_bytes = retained_bytes.saturating_add(backup.size_bytes);
        }
    }
    Ok(remove)
}

pub fn prune_managed_backups(
    directory: &Path,
    policy: BackupRetentionPolicy,
    now_ms: i64,
) -> Result<BackupPruneReport, BackupCatalogError> {
    let backups = list_managed_backups(directory)?;
    let names = plan_backup_retention(&backups, policy, now_ms)?;
    let mut report = BackupPruneReport::default();
    for name in names {
        let path = directory.join(&name);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                report.failed.push(name);
                continue;
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            report.failed.push(name);
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                report.removed_bytes = report.removed_bytes.saturating_add(metadata.len());
                report.removed.push(name);
            }
            Err(_) => report.failed.push(name),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backup(name: &str, size_bytes: u64, modified_ms: i64) -> ManagedBackupFile {
        ManagedBackupFile {
            name: name.to_owned(),
            size_bytes,
            modified_ms,
            validation: ManagedBackupValidation::default(),
        }
    }

    #[test]
    fn retention_policy_keeps_newest_and_enforces_all_limits() {
        let backups = vec![
            backup("newest.orbitbackup", 4096, 1_000),
            backup("too-many.orbitbackup", 1024, 900),
            backup("too-large.orbitbackup", 7168, 800),
            backup("expired.orbitbackup", 1024, 0),
        ];
        let policy = BackupRetentionPolicy {
            max_count: 2,
            max_total_bytes: 6144,
            max_age_days: 10,
        };
        let now = 1_000 + 11 * 24 * 60 * 60 * 1_000;
        assert_eq!(
            plan_backup_retention(&backups, policy, now).expect("plan"),
            vec![
                "too-many.orbitbackup",
                "too-large.orbitbackup",
                "expired.orbitbackup"
            ]
        );
        assert_eq!(
            plan_backup_retention(&backups[..1], policy, now).expect("single"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn catalog_ignores_other_files_symlinks_and_prunes_safely() {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::write(temp.path().join("one.orbitbackup"), b"hello").expect("write");
        fs::write(temp.path().join("two.orbitbackup"), b"world!").expect("write");
        fs::write(temp.path().join("ignored.txt"), b"ignore").expect("write");
        let backups = list_managed_backups(temp.path()).expect("list");
        assert_eq!(backups.len(), 2);
        assert!(
            backups
                .iter()
                .all(|backup| backup.name.ends_with(".orbitbackup"))
        );
        assert!(backups.iter().all(|backup| !backup.validation.is_valid()));
        assert!(
            backups
                .iter()
                .all(|backup| backup.validation.failure_reason().is_some())
        );

        let report = prune_managed_backups(
            temp.path(),
            BackupRetentionPolicy {
                max_count: 1,
                max_total_bytes: 1024,
                max_age_days: 30,
            },
            current_time_ms().saturating_add(1_000),
        )
        .expect("prune");
        assert_eq!(report.removed.len(), 1);
        assert!(report.failed.is_empty());
        assert_eq!(
            list_managed_backups(temp.path()).expect("remaining").len(),
            1
        );
        assert!(temp.path().join("ignored.txt").is_file());
    }

    #[test]
    fn rejects_symlink_catalog_directory() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let temp = tempfile::tempdir().expect("tempdir");
            let target = temp.path().join("real");
            fs::create_dir(&target).expect("dir");
            let link = temp.path().join("link");
            symlink(&target, &link).expect("symlink");
            assert!(matches!(
                list_managed_backups(&link),
                Err(BackupCatalogError::UnsafeDirectory(_))
            ));
        }
    }
}

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{NativeRuntime, RuntimeError};

pub const DOWNLOAD_RETENTION_SETTING_KEY: &str = "downloads.retention.v1";
pub const DEFAULT_DOWNLOAD_MAX_AGE_DAYS: u32 = 7;
pub const DEFAULT_DOWNLOAD_MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
pub const MIN_DOWNLOAD_MAX_AGE_DAYS: u32 = 1;
pub const MAX_DOWNLOAD_MAX_AGE_DAYS: u32 = 365;
pub const MIN_DOWNLOAD_MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_DOWNLOAD_MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024 * 1024;
const MAX_CLEANUP_DEPTH: usize = 64;
const MAX_CLEANUP_ENTRIES: usize = 100_000;
const STALE_PARTIAL_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadRetentionPolicy {
    pub max_age_days: u32,
    pub max_total_bytes: u64,
}

impl Default for DownloadRetentionPolicy {
    fn default() -> Self {
        Self {
            max_age_days: DEFAULT_DOWNLOAD_MAX_AGE_DAYS,
            max_total_bytes: DEFAULT_DOWNLOAD_MAX_TOTAL_BYTES,
        }
    }
}

impl DownloadRetentionPolicy {
    pub fn validate(&self) -> Result<(), RuntimeError> {
        if !(MIN_DOWNLOAD_MAX_AGE_DAYS..=MAX_DOWNLOAD_MAX_AGE_DAYS).contains(&self.max_age_days) {
            return Err(RuntimeError::InvalidArgument(format!(
                "下载缓存保留天数必须在 {MIN_DOWNLOAD_MAX_AGE_DAYS} 到 {MAX_DOWNLOAD_MAX_AGE_DAYS} 之间"
            )));
        }
        if !(MIN_DOWNLOAD_MAX_TOTAL_BYTES..=MAX_DOWNLOAD_MAX_TOTAL_BYTES)
            .contains(&self.max_total_bytes)
        {
            return Err(RuntimeError::InvalidArgument(format!(
                "下载缓存容量必须在 {MIN_DOWNLOAD_MAX_TOTAL_BYTES} 字节到 {MAX_DOWNLOAD_MAX_TOTAL_BYTES} 字节之间"
            )));
        }
        Ok(())
    }

    pub fn age_ms(&self) -> i64 {
        i64::from(self.max_age_days)
            .saturating_mul(24)
            .saturating_mul(60)
            .saturating_mul(60)
            .saturating_mul(1_000)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadCleanupReport {
    pub scanned_files: u64,
    pub removed_files: u64,
    pub removed_directories: u64,
    pub removed_stale_partials: u64,
    pub freed_bytes: u64,
    pub kept_files: u64,
    pub kept_bytes: u64,
    pub skipped_symlinks: u64,
    pub failed: u64,
}

#[derive(Debug)]
struct CleanupFile {
    path: PathBuf,
    bytes: u64,
    modified_ms: i64,
    stale_partial: bool,
}

impl NativeRuntime {
    pub fn download_retention_policy_blocking(
        &self,
    ) -> Result<DownloadRetentionPolicy, RuntimeError> {
        let settings = self.settings_blocking()?;
        let policy = settings
            .extra
            .get(DOWNLOAD_RETENTION_SETTING_KEY)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .filter(|policy: &DownloadRetentionPolicy| policy.validate().is_ok())
            .unwrap_or_default();
        Ok(policy)
    }

    pub fn save_download_retention_policy_blocking(
        &self,
        policy: DownloadRetentionPolicy,
    ) -> Result<(), RuntimeError> {
        policy.validate()?;
        let value = serde_json::to_value(policy).map_err(|error| {
            RuntimeError::Internal(format!("编码下载缓存保留策略失败: {error}"))
        })?;
        self.update_settings_blocking(move |settings| {
            settings
                .extra
                .insert(DOWNLOAD_RETENTION_SETTING_KEY.to_owned(), value);
        })
        .map(|_| ())
    }

    pub fn cleanup_sftp_downloads_blocking(
        &self,
        policy: Option<DownloadRetentionPolicy>,
    ) -> Result<DownloadCleanupReport, RuntimeError> {
        let policy = match policy {
            Some(policy) => {
                policy.validate()?;
                policy
            }
            None => self.download_retention_policy_blocking()?,
        };
        cleanup_download_root(&self.paths().data_dir.join("downloads"), &policy, now_ms())
    }
}

fn cleanup_download_root(
    root: &Path,
    policy: &DownloadRetentionPolicy,
    now_ms: i64,
) -> Result<DownloadCleanupReport, RuntimeError> {
    policy.validate()?;
    let mut report = DownloadCleanupReport::default();
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(error) => return Err(RuntimeError::io("检查下载缓存目录", root, error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::invalid_path(
            root,
            "下载缓存根路径不是普通目录",
        ));
    }

    let mut pending = vec![(root.to_path_buf(), 0_usize)];
    let mut directories = Vec::new();
    let mut files = Vec::new();
    let mut entries = 0_usize;
    while let Some((directory, depth)) = pending.pop() {
        let read_dir = fs::read_dir(&directory)
            .map_err(|error| RuntimeError::io("读取下载缓存目录", &directory, error))?;
        for entry in read_dir {
            entries += 1;
            if entries > MAX_CLEANUP_ENTRIES {
                return Err(RuntimeError::InvalidArgument(format!(
                    "下载缓存条目超过 {MAX_CLEANUP_ENTRIES} 项，拒绝继续扫描"
                )));
            }
            let entry =
                entry.map_err(|error| RuntimeError::io("读取下载缓存条目", &directory, error))?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| RuntimeError::io("检查下载缓存条目", &path, error))?;
            if metadata.file_type().is_symlink() {
                report.skipped_symlinks += 1;
                continue;
            }
            if metadata.is_dir() {
                if depth >= MAX_CLEANUP_DEPTH {
                    return Err(RuntimeError::InvalidArgument(format!(
                        "下载缓存目录层级超过 {MAX_CLEANUP_DEPTH} 层"
                    )));
                }
                directories.push((path.clone(), depth + 1));
                pending.push((path, depth + 1));
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            report.scanned_files += 1;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            files.push(CleanupFile {
                path,
                bytes: metadata.len(),
                modified_ms: system_time_ms(metadata.modified().ok()),
                stale_partial: name.starts_with('.') && name.ends_with(".orbitpart"),
            });
        }
    }

    let age_cutoff = now_ms.saturating_sub(policy.age_ms());
    let partial_cutoff = now_ms.saturating_sub(STALE_PARTIAL_MAX_AGE_MS);
    let mut kept = Vec::new();
    for file in files {
        let expired = if file.stale_partial {
            file.modified_ms <= partial_cutoff
        } else {
            file.modified_ms <= age_cutoff
        };
        if expired {
            match fs::remove_file(&file.path) {
                Ok(()) => {
                    report.removed_files += 1;
                    report.freed_bytes = report.freed_bytes.saturating_add(file.bytes);
                    if file.stale_partial {
                        report.removed_stale_partials += 1;
                    }
                }
                Err(_) => {
                    report.failed += 1;
                    kept.push(file);
                }
            }
        } else {
            kept.push(file);
        }
    }

    kept.sort_by_key(|file| (file.modified_ms, file.path.clone()));
    let mut total_bytes = kept
        .iter()
        .fold(0_u64, |total, file| total.saturating_add(file.bytes));
    let mut retained = Vec::with_capacity(kept.len());
    for file in kept {
        if total_bytes > policy.max_total_bytes {
            match fs::remove_file(&file.path) {
                Ok(()) => {
                    total_bytes = total_bytes.saturating_sub(file.bytes);
                    report.removed_files += 1;
                    report.freed_bytes = report.freed_bytes.saturating_add(file.bytes);
                    if file.stale_partial {
                        report.removed_stale_partials += 1;
                    }
                }
                Err(_) => {
                    report.failed += 1;
                    retained.push(file);
                }
            }
        } else {
            retained.push(file);
        }
    }
    report.kept_files = retained.len() as u64;
    report.kept_bytes = retained
        .iter()
        .fold(0_u64, |total, file| total.saturating_add(file.bytes));

    directories.sort_by_key(|(path, depth)| (std::cmp::Reverse(*depth), path.clone()));
    for (directory, _) in directories {
        match fs::remove_dir(&directory) {
            Ok(()) => report.removed_directories += 1,
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
            Err(_) => report.failed += 1,
        }
    }
    Ok(report)
}

fn system_time_ms(time: Option<SystemTime>) -> i64 {
    time.and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or_default()
}

fn now_ms() -> i64 {
    system_time_ms(Some(SystemTime::now()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(path: &Path, bytes: usize, modified_ms: i64) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, vec![b'x'; bytes]).expect("write file");
        let timestamp = UNIX_EPOCH + std::time::Duration::from_millis(modified_ms as u64);
        fs::File::options()
            .write(true)
            .open(path)
            .expect("open file")
            .set_modified(timestamp)
            .expect("set mtime");
    }

    #[test]
    fn policy_validation_and_zero_handling_are_strict() {
        let policy = DownloadRetentionPolicy::default();
        assert!(policy.validate().is_ok());
        assert!(
            DownloadRetentionPolicy {
                max_age_days: 0,
                ..policy
            }
            .validate()
            .is_err()
        );
        assert!(
            DownloadRetentionPolicy {
                max_total_bytes: MIN_DOWNLOAD_MAX_TOTAL_BYTES - 1,
                ..policy
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn cleanup_enforces_age_stale_partials_and_empty_dirs() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("downloads");
        let now = 10_000_000_000_i64;
        let day = 24 * 60 * 60 * 1000_i64;
        write_file(&root.join("expired.bin"), 40, now - 10 * day);
        write_file(&root.join("oldest.bin"), 60, now - 5 * day);
        write_file(&root.join("middle.bin"), 60, now - 4 * day);
        write_file(&root.join("newest.bin"), 60, now - 3 * day);
        write_file(&root.join(".stale.bin.pid-1.orbitpart"), 20, now - day - 1);
        write_file(&root.join(".active.bin.pid-2.orbitpart"), 20, now - 1_000);
        write_file(&root.join("nested/keep.bin"), 10, now - day);
        fs::create_dir_all(root.join("empty/deep")).expect("empty directories");

        #[cfg(unix)]
        {
            let outside = temp.path().join("outside.bin");
            fs::write(&outside, vec![b'o'; 100]).expect("outside");
            std::os::unix::fs::symlink(&outside, root.join("link.bin")).expect("symlink");
        }

        let policy = DownloadRetentionPolicy {
            max_age_days: 7,
            max_total_bytes: MIN_DOWNLOAD_MAX_TOTAL_BYTES,
        };
        let report = cleanup_download_root(&root, &policy, now).expect("cleanup");
        assert_eq!(report.removed_stale_partials, 1);
        assert!(!root.join("expired.bin").exists());
        assert!(!root.join(".stale.bin.pid-1.orbitpart").exists());
        assert!(root.join("middle.bin").exists());
        assert!(root.join("nested/keep.bin").exists());
        assert!(root.join(".active.bin.pid-2.orbitpart").exists());
        assert!(!root.join("empty").exists());
        assert_eq!(report.removed_directories, 2);
        #[cfg(unix)]
        {
            assert_eq!(report.skipped_symlinks, 1);
            assert!(temp.path().join("outside.bin").exists());
        }

        let before = report.kept_bytes;
        assert!(before <= MIN_DOWNLOAD_MAX_TOTAL_BYTES);
    }

    #[test]
    fn capacity_limit_removes_oldest_files_until_under_budget() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("downloads");
        let now = 10_000_000_000_i64;
        let minute = 60_000_i64;
        write_file(&root.join("a.bin"), 8 * 1024 * 1024, now - 3 * minute);
        write_file(&root.join("b.bin"), 8 * 1024 * 1024, now - 2 * minute);
        write_file(&root.join("c.bin"), 8 * 1024 * 1024, now - minute);
        let report = cleanup_download_root(
            &root,
            &DownloadRetentionPolicy {
                max_age_days: 7,
                max_total_bytes: MIN_DOWNLOAD_MAX_TOTAL_BYTES,
            },
            now,
        )
        .expect("cleanup");
        assert_eq!(report.removed_files, 1);
        assert_eq!(report.kept_files, 2);
        assert!(!root.join("a.bin").exists());
        assert!(root.join("b.bin").exists());
        assert!(root.join("c.bin").exists());
    }
}

use std::path::Path;

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::error::TransportError;
use crate::ssh::ConnectionGuard;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SftpEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified_ms: Option<i64>,
    pub permissions: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SftpFileStat {
    pub size: u64,
    pub modified_ms: Option<i64>,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
}

pub struct SftpClient {
    session: SftpSession,
    _guard: ConnectionGuard,
}

impl SftpClient {
    pub(crate) fn new(session: SftpSession, guard: ConnectionGuard) -> Self {
        Self {
            session,
            _guard: guard,
        }
    }

    pub async fn canonicalize(&self, path: &str) -> Result<String, TransportError> {
        self.session.canonicalize(path).await.map_err(sftp_error)
    }

    pub async fn list_dir(&self, path: &str) -> Result<Vec<SftpEntry>, TransportError> {
        let root = self.session.canonicalize(path).await.map_err(sftp_error)?;
        let read_dir = self
            .session
            .read_dir(root.as_str())
            .await
            .map_err(sftp_error)?;
        let mut entries = Vec::new();
        for entry in read_dir {
            let name = entry.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let metadata = entry.metadata();
            entries.push(SftpEntry {
                path: join_remote(&root, &name),
                name,
                is_dir: metadata.is_dir(),
                is_symlink: metadata.is_symlink(),
                size: metadata.len(),
                modified_ms: file_modified_ms(&metadata),
                permissions: metadata.permissions.map(|mode| mode & 0o7777),
            });
        }
        entries.sort_by(|left, right| {
            right
                .is_dir
                .cmp(&left.is_dir)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
        });
        Ok(entries)
    }

    pub async fn download<F>(
        &self,
        remote_path: &str,
        local_path: &Path,
        cancel: &CancellationToken,
        mut on_progress: F,
    ) -> Result<u64, TransportError>
    where
        F: FnMut(u64, Option<u64>) + Send,
    {
        let mut remote = self.session.open(remote_path).await.map_err(sftp_error)?;
        let total = remote.metadata().await.ok().map(|metadata| metadata.len());
        if let Some(parent) = local_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| TransportError::Ssh(format!("创建下载目录失败: {error}")))?;
        }
        // Download into a sibling temporary file and rename only once the
        // whole file arrived, so a cancelled or failed transfer never
        // damages an existing local file.
        let temporary_path = temporary_sibling_path(local_path);
        let result: Result<u64, TransportError> = async {
            let mut local = tokio::fs::File::create(&temporary_path)
                .await
                .map_err(|error| TransportError::Ssh(format!("创建本地文件失败: {error}")))?;
            let mut buffer = vec![0_u8; 64 * 1024];
            let mut written = 0_u64;
            loop {
                let read = tokio::select! {
                    _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                    read = remote.read(&mut buffer) => read
                        .map_err(|error| TransportError::Ssh(format!("读取远程文件失败: {error}")))?,
                };
                if read == 0 {
                    break;
                }
                local
                    .write_all(&buffer[..read])
                    .await
                    .map_err(|error| TransportError::Ssh(format!("写入本地文件失败: {error}")))?;
                written += read as u64;
                on_progress(written, total);
            }
            local
                .flush()
                .await
                .map_err(|error| TransportError::Ssh(format!("刷新本地文件失败: {error}")))?;
            local
                .sync_all()
                .await
                .map_err(|error| TransportError::Ssh(format!("同步本地文件失败: {error}")))?;
            drop(local);
            commit_download(&temporary_path, local_path).await?;
            Ok(written)
        }
        .await;
        let _ = remote.close().await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&temporary_path).await;
        }
        result
    }

    pub async fn upload<F>(
        &self,
        local_path: &Path,
        remote_path: &str,
        cancel: &CancellationToken,
        mut on_progress: F,
    ) -> Result<u64, TransportError>
    where
        F: FnMut(u64, Option<u64>) + Send,
    {
        let mut local = tokio::fs::File::open(local_path)
            .await
            .map_err(|error| TransportError::Ssh(format!("打开本地文件失败: {error}")))?;
        let total = local.metadata().await.ok().map(|metadata| metadata.len());
        let mut remote = self.session.create(remote_path).await.map_err(sftp_error)?;
        let mut buffer = vec![0_u8; 64 * 1024];
        let mut sent = 0_u64;
        loop {
            if cancel.is_cancelled() {
                let _ = remote.close().await;
                let _ = self.session.remove_file(remote_path).await;
                return Err(TransportError::Cancelled);
            }
            let read = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = remote.close().await;
                    let _ = self.session.remove_file(remote_path).await;
                    return Err(TransportError::Cancelled);
                }
                read = local.read(&mut buffer) => read
                    .map_err(|error| TransportError::Ssh(format!("读取本地文件失败: {error}")))?,
            };
            if read == 0 {
                break;
            }
            remote
                .write_all(&buffer[..read])
                .await
                .map_err(|error| TransportError::Ssh(format!("写入远程文件失败: {error}")))?;
            sent += read as u64;
            on_progress(sent, total);
        }
        remote
            .flush()
            .await
            .map_err(|error| TransportError::Ssh(format!("刷新远程文件失败: {error}")))?;
        remote
            .close()
            .await
            .map_err(|error| TransportError::Ssh(format!("关闭远程文件失败: {error}")))?;
        Ok(sent)
    }

    pub async fn copy_file(
        &self,
        source_path: &str,
        target_path: &str,
        cancel: &CancellationToken,
    ) -> Result<u64, TransportError> {
        let mut source = self.session.open(source_path).await.map_err(sftp_error)?;
        if source
            .metadata()
            .await
            .is_ok_and(|metadata| metadata.is_dir())
        {
            let _ = source.close().await;
            return Err(TransportError::Ssh(
                "源路径是目录，不能按文件复制".to_owned(),
            ));
        }
        let mut target = self.session.create(target_path).await.map_err(sftp_error)?;
        let result = async {
            let mut buffer = vec![0_u8; 64 * 1024];
            let mut copied = 0_u64;
            loop {
                let read = tokio::select! {
                    _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                    read = source.read(&mut buffer) => read.map_err(|error| {
                        TransportError::Ssh(format!("读取远程源文件失败: {error}"))
                    })?,
                };
                if read == 0 {
                    break;
                }
                target.write_all(&buffer[..read]).await.map_err(|error| {
                    TransportError::Ssh(format!("写入远程目标文件失败: {error}"))
                })?;
                copied += read as u64;
            }
            target
                .flush()
                .await
                .map_err(|error| TransportError::Ssh(format!("刷新远程目标文件失败: {error}")))?;
            Ok(copied)
        }
        .await;
        let close_result = target
            .close()
            .await
            .map_err(|error| TransportError::Ssh(format!("关闭远程目标文件失败: {error}")));
        let result = match (result, close_result) {
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error),
            (Ok(copied), Ok(())) => Ok(copied),
        };
        if result.is_err() {
            let _ = self.session.remove_file(target_path).await;
        }
        let _ = source.close().await;
        result
    }

    pub async fn stat(&self, remote_path: &str) -> Result<Option<SftpFileStat>, TransportError> {
        match self.session.metadata(remote_path).await {
            Ok(metadata) => Ok(Some(file_stat(&metadata))),
            Err(russh_sftp::client::error::Error::Status(status))
                if status.status_code == StatusCode::NoSuchFile =>
            {
                Ok(None)
            }
            Err(error) => Err(sftp_error(error)),
        }
    }

    /// Like [`Self::stat`] but never follows a symbolic link at the final path
    /// component. Callers that operate on a path tree root use this to reject
    /// symlinks instead of traversing through them.
    pub async fn lstat(&self, remote_path: &str) -> Result<Option<SftpFileStat>, TransportError> {
        match self.session.symlink_metadata(remote_path).await {
            Ok(metadata) => Ok(Some(file_stat(&metadata))),
            Err(russh_sftp::client::error::Error::Status(status))
                if status.status_code == StatusCode::NoSuchFile =>
            {
                Ok(None)
            }
            Err(error) => Err(sftp_error(error)),
        }
    }

    pub async fn read_file(
        &self,
        remote_path: &str,
        max_bytes: u64,
    ) -> Result<(Vec<u8>, SftpFileStat), TransportError> {
        let mut remote = self.session.open(remote_path).await.map_err(sftp_error)?;
        let stat = remote
            .metadata()
            .await
            .ok()
            .map(|metadata| file_stat(&metadata))
            .unwrap_or(SftpFileStat {
                size: 0,
                modified_ms: None,
                is_dir: false,
                is_file: true,
                is_symlink: false,
            });
        if stat.is_dir {
            let _ = remote.close().await;
            return Err(TransportError::Ssh(
                "目标是目录，无法作为文本文件打开".to_owned(),
            ));
        }
        if stat.size > max_bytes {
            let _ = remote.close().await;
            return Err(TransportError::SftpTooLarge(max_bytes));
        }
        let mut data = Vec::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        loop {
            let read = remote
                .read(&mut buffer)
                .await
                .map_err(|error| TransportError::Ssh(format!("读取远程文件失败: {error}")))?;
            if read == 0 {
                break;
            }
            if (data.len() + read) as u64 > max_bytes {
                let _ = remote.close().await;
                return Err(TransportError::SftpTooLarge(max_bytes));
            }
            data.extend_from_slice(&buffer[..read]);
        }
        let _ = remote.close().await;
        Ok((data, stat))
    }

    pub async fn read_prefix(
        &self,
        remote_path: &str,
        max_bytes: usize,
    ) -> Result<(Vec<u8>, SftpFileStat, bool), TransportError> {
        let mut remote = self.session.open(remote_path).await.map_err(sftp_error)?;
        let stat = remote
            .metadata()
            .await
            .ok()
            .map(|metadata| file_stat(&metadata))
            .unwrap_or(SftpFileStat {
                size: 0,
                modified_ms: None,
                is_dir: false,
                is_file: true,
                is_symlink: false,
            });
        if stat.is_dir {
            let _ = remote.close().await;
            return Err(TransportError::Ssh(
                "目标是目录，无法作为文件读取".to_owned(),
            ));
        }
        let mut data = Vec::with_capacity(max_bytes.min(64 * 1024));
        let mut buffer = vec![0_u8; 16 * 1024];
        let mut truncated = false;
        while data.len() <= max_bytes {
            let read = remote
                .read(&mut buffer)
                .await
                .map_err(|error| TransportError::Ssh(format!("读取远程文件失败: {error}")))?;
            if read == 0 {
                break;
            }
            let remaining = max_bytes - data.len();
            if read > remaining {
                data.extend_from_slice(&buffer[..remaining]);
                truncated = true;
                break;
            }
            data.extend_from_slice(&buffer[..read]);
        }
        if !truncated && data.len() == max_bytes && stat.size > max_bytes as u64 {
            truncated = true;
        }
        let _ = remote.close().await;
        Ok((data, stat, truncated))
    }

    pub async fn write_file(
        &self,
        remote_path: &str,
        bytes: &[u8],
        expected: Option<&SftpFileStat>,
    ) -> Result<SftpFileStat, TransportError> {
        if self
            .lstat(remote_path)
            .await?
            .is_some_and(|stat| stat.is_symlink)
        {
            return Err(TransportError::SftpConflict(
                "目标是符号链接，拒绝写入".to_owned(),
            ));
        }
        let current = self.stat(remote_path).await?;
        match (current.as_ref(), expected) {
            (None, None) => {}
            (Some(actual), Some(expected)) => {
                if actual.size != expected.size || actual.modified_ms != expected.modified_ms {
                    return Err(TransportError::SftpConflict(format!(
                        "期望 {} 字节 / {:?}，远端为 {} 字节 / {:?}",
                        expected.size, expected.modified_ms, actual.size, actual.modified_ms
                    )));
                }
            }
            (Some(_), None) => {
                return Err(TransportError::SftpConflict(
                    "远端已存在同名文件".to_owned(),
                ));
            }
            (None, Some(_)) => {
                return Err(TransportError::SftpConflict(
                    "远端文件已被删除或移动".to_owned(),
                ));
            }
        }
        // Write to a sibling temporary path and rename over the destination
        // only after the content is flushed, so a interrupted write cannot
        // leave a truncated remote file behind.
        let temporary_path = format!(
            "{}.orbitdesk-tmp-{}-{}",
            remote_path,
            std::process::id(),
            unix_nanos()
        );
        let write_result: Result<(), TransportError> = async {
            let mut remote = self
                .session
                .create(temporary_path.as_str())
                .await
                .map_err(sftp_error)?;
            remote
                .write_all(bytes)
                .await
                .map_err(|error| TransportError::Ssh(format!("写入远程文件失败: {error}")))?;
            remote
                .flush()
                .await
                .map_err(|error| TransportError::Ssh(format!("刷新远程文件失败: {error}")))?;
            remote
                .close()
                .await
                .map_err(|error| TransportError::Ssh(format!("关闭远程文件失败: {error}")))?;
            self.rename(&temporary_path, remote_path).await
        }
        .await;
        if write_result.is_err() {
            let _ = self.session.remove_file(temporary_path.as_str()).await;
            write_result?;
        }
        Ok(self.stat(remote_path).await?.unwrap_or(SftpFileStat {
            size: bytes.len() as u64,
            modified_ms: None,
            is_dir: false,
            is_file: true,
            is_symlink: false,
        }))
    }

    pub async fn create_dir(&self, remote_path: &str) -> Result<(), TransportError> {
        self.session
            .create_dir(remote_path)
            .await
            .map_err(sftp_error)
    }

    pub async fn remove_file(&self, remote_path: &str) -> Result<(), TransportError> {
        self.session
            .remove_file(remote_path)
            .await
            .map_err(sftp_error)
    }

    pub async fn remove_dir(&self, remote_path: &str) -> Result<(), TransportError> {
        self.session
            .remove_dir(remote_path)
            .await
            .map_err(sftp_error)
    }

    pub async fn rename(&self, old_path: &str, new_path: &str) -> Result<(), TransportError> {
        self.session
            .rename(old_path, new_path)
            .await
            .map_err(sftp_error)
    }

    pub async fn set_permissions(
        &self,
        remote_path: &str,
        mode: u32,
    ) -> Result<(), TransportError> {
        let metadata = self
            .session
            .metadata(remote_path)
            .await
            .map_err(sftp_error)?;
        let mut attributes = FileAttributes::empty();
        attributes.permissions =
            Some((metadata.permissions.unwrap_or_default() & !0o7777) | (mode & 0o7777));
        self.session
            .set_metadata(remote_path, attributes)
            .await
            .map_err(sftp_error)
    }

    pub async fn close(self) -> Result<(), TransportError> {
        self.session.close().await.map_err(sftp_error)
    }
}

fn file_modified_ms(metadata: &FileAttributes) -> Option<i64> {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
}

fn file_stat(metadata: &FileAttributes) -> SftpFileStat {
    SftpFileStat {
        size: metadata.len(),
        modified_ms: file_modified_ms(metadata),
        is_dir: metadata.is_dir(),
        is_file: metadata.file_type().is_file(),
        is_symlink: metadata.is_symlink(),
    }
}

fn join_remote(root: &str, name: &str) -> String {
    if root == "/" {
        format!("/{name}")
    } else {
        format!("{}/{}", root.trim_end_matches('/'), name)
    }
}

fn unix_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

fn temporary_sibling_path(path: &Path) -> std::path::PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download");
    path.with_file_name(format!(
        ".{file_name}.{}-{}.orbitpart",
        std::process::id(),
        unix_nanos()
    ))
}

async fn commit_download(temporary_path: &Path, local_path: &Path) -> Result<(), TransportError> {
    match tokio::fs::symlink_metadata(local_path).await {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return tokio::fs::rename(temporary_path, local_path)
                .await
                .map_err(|error| TransportError::Ssh(format!("提交本地文件失败: {error}")));
        }
        Err(error) => {
            return Err(TransportError::Ssh(format!("检查本地目标失败: {error}")));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(TransportError::Ssh(
                "本地目标不是普通文件，拒绝覆盖".to_owned(),
            ));
        }
        Ok(_) => {}
    }

    // POSIX rename replaces an existing regular file atomically. Platforms
    // that reject replacing an existing target fall back to a same-directory
    // backup and restore the original if the second rename fails.
    if tokio::fs::rename(temporary_path, local_path).await.is_ok() {
        return Ok(());
    }
    let backup_path = temporary_sibling_path(local_path);
    tokio::fs::rename(local_path, &backup_path)
        .await
        .map_err(|error| TransportError::Ssh(format!("备份本地文件失败: {error}")))?;
    match tokio::fs::rename(temporary_path, local_path).await {
        Ok(()) => {
            let _ = tokio::fs::remove_file(&backup_path).await;
            Ok(())
        }
        Err(error) => match tokio::fs::rename(&backup_path, local_path).await {
            Ok(()) => Err(TransportError::Ssh(format!("替换本地文件失败: {error}"))),
            Err(restore_error) => Err(TransportError::Ssh(format!(
                "替换本地文件失败: {error}；恢复原文件失败: {restore_error}"
            ))),
        },
    }
}

fn sftp_error(error: russh_sftp::client::error::Error) -> TransportError {
    TransportError::Ssh(format!("SFTP: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn download_commit_replaces_regular_files_and_cleans_backups() {
        let temp = tempfile::tempdir().expect("tempdir");
        let target = temp.path().join("report.txt");
        let staged = temp.path().join(".report.txt.staged.orbitpart");
        tokio::fs::write(&staged, b"new content")
            .await
            .expect("write staged");
        commit_download(&staged, &target)
            .await
            .expect("initial commit");
        assert_eq!(
            tokio::fs::read(&target).await.expect("read"),
            b"new content"
        );

        tokio::fs::write(&staged, b"replaced content")
            .await
            .expect("write replacement");
        commit_download(&staged, &target)
            .await
            .expect("replace commit");
        assert_eq!(
            tokio::fs::read(&target).await.expect("read replaced"),
            b"replaced content"
        );
        let mut entries = tokio::fs::read_dir(temp.path()).await.expect("read dir");
        let mut names = Vec::new();
        while let Some(entry) = entries.next_entry().await.expect("entry") {
            names.push(entry.file_name());
        }
        assert_eq!(names, vec![std::ffi::OsString::from("report.txt")]);
    }

    #[tokio::test]
    async fn download_commit_refuses_directories_and_leaves_source_intact() {
        let temp = tempfile::tempdir().expect("tempdir");
        let target = temp.path().join("existing");
        let staged = temp.path().join(".existing.staged.orbitpart");
        tokio::fs::create_dir(&target).await.expect("target dir");
        tokio::fs::write(&staged, b"staged")
            .await
            .expect("write staged");
        let error = commit_download(&staged, &target)
            .await
            .expect_err("directory target must be rejected");
        assert!(error.to_string().contains("拒绝覆盖"));
        assert!(target.is_dir());
        assert_eq!(tokio::fs::read(&staged).await.expect("staged"), b"staged");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn download_commit_refuses_symlink_targets() {
        let temp = tempfile::tempdir().expect("tempdir");
        let outside = temp.path().join("outside.txt");
        let target = temp.path().join("link.txt");
        let staged = temp.path().join(".link.staged.orbitpart");
        tokio::fs::write(&outside, b"keep").await.expect("outside");
        std::os::unix::fs::symlink(&outside, &target).expect("symlink");
        tokio::fs::write(&staged, b"staged")
            .await
            .expect("write staged");
        assert!(commit_download(&staged, &target).await.is_err());
        assert_eq!(tokio::fs::read(&outside).await.expect("outside"), b"keep");
        assert!(staged.exists());
    }
}

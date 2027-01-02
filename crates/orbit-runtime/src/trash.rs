use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use orbit_domain::{
    MachineId, TrashBatchAddRequest, TrashBatchDeleteRequest, TrashBatchErrorCode,
    TrashBatchFailure, TrashBatchRestoreRequest, TrashBatchResult, TrashDeletePolicy, TrashEntry,
    TrashId, TrashKind, TrashPolicy, TrashQuery, validate_trash_restore_destination,
};

use crate::notes::note_id_from_trash_entry;
use crate::{NativeRuntime, RuntimeError};

const LOCAL_TRASH_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const LOCAL_TRASH_MAX_ENTRIES: usize = 10_000;
const LOCAL_TRASH_MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalTrashMove {
    pub entry: TrashEntry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashUsage {
    pub entry_count: u64,
    pub total_bytes: u64,
    pub expired_count: u64,
}

impl NativeRuntime {
    pub async fn list_trash(&self, query: &TrashQuery) -> Result<Vec<TrashEntry>, RuntimeError> {
        Ok(self.repository()?.list_trash(query)?)
    }

    pub fn list_trash_blocking(&self, query: &TrashQuery) -> Result<Vec<TrashEntry>, RuntimeError> {
        Ok(self.repository()?.list_trash(query)?)
    }

    pub async fn get_trash_entry(&self, id: &TrashId) -> Result<Option<TrashEntry>, RuntimeError> {
        Ok(self.repository()?.get_trash_entry(id)?)
    }

    pub fn get_trash_entry_blocking(
        &self,
        id: &TrashId,
    ) -> Result<Option<TrashEntry>, RuntimeError> {
        Ok(self.repository()?.get_trash_entry(id)?)
    }

    pub async fn add_trash_entry_metadata(
        &self,
        entry: TrashEntry,
    ) -> Result<TrashBatchResult, RuntimeError> {
        Ok(self.repository()?.add_trash_entries(TrashBatchAddRequest {
            entries: vec![entry],
        })?)
    }

    pub fn add_trash_entry_metadata_blocking(
        &self,
        entry: TrashEntry,
    ) -> Result<TrashBatchResult, RuntimeError> {
        Ok(self.repository()?.add_trash_entries(TrashBatchAddRequest {
            entries: vec![entry],
        })?)
    }

    pub async fn move_local_path_to_trash(
        &self,
        path: PathBuf,
        source_node_id: Option<MachineId>,
        tags: Vec<String>,
        remark: Option<String>,
    ) -> Result<LocalTrashMove, RuntimeError> {
        self.move_local_path_to_trash_blocking(&path, source_node_id, tags, remark)
    }

    pub fn move_local_path_to_trash_blocking(
        &self,
        path: &Path,
        source_node_id: Option<MachineId>,
        tags: Vec<String>,
        remark: Option<String>,
    ) -> Result<LocalTrashMove, RuntimeError> {
        let repository = self.repository()?;
        let data_dir = self.paths().data_dir.clone();
        let trash_root = data_dir.join("trash");
        ensure_private_directory(&trash_root)?;
        let (canonical_source, kind, size_bytes) =
            validate_local_source(path, &data_dir, &trash_root)?;
        let original_path = canonical_source
            .to_str()
            .ok_or_else(|| RuntimeError::InvalidArgument("本机路径必须是 UTF-8".to_owned()))?
            .to_owned();
        let id = TrashId::generate();
        let stored_relative_path = format!("objects/{id}");
        let remark = remark.unwrap_or_default();
        let entry = TrashEntry::new(
            id.clone(),
            kind,
            original_path,
            stored_relative_path.clone(),
            size_bytes,
            now_ms(),
            None,
            source_node_id,
            tags,
            remark,
        )?;
        let payload_path = trash_root.join(&stored_relative_path);
        if let Some(parent) = payload_path.parent() {
            ensure_private_directory(parent)?;
        }
        if fs::symlink_metadata(&payload_path).is_ok() {
            return Err(RuntimeError::InvalidPath {
                path: payload_path,
                reason: "回收站目标已存在".to_owned(),
            });
        }
        move_local_payload(&canonical_source, &payload_path)?;
        let added = repository.add_trash_entries(TrashBatchAddRequest {
            entries: vec![entry.clone()],
        });
        match added {
            Ok(result) if result.is_complete_success() => {
                let stored = repository.get_trash_entry(&id)?.unwrap_or(entry);
                Ok(LocalTrashMove { entry: stored })
            }
            Ok(_) => {
                let _ = move_local_payload(&payload_path, &canonical_source);
                Err(RuntimeError::InvalidArgument(
                    "无法记录回收站条目".to_owned(),
                ))
            }
            Err(error) => {
                let _ = move_local_payload(&payload_path, &canonical_source);
                Err(RuntimeError::Domain(error))
            }
        }
    }

    pub async fn restore_trash_entries(
        &self,
        request: TrashBatchRestoreRequest,
    ) -> Result<TrashBatchResult, RuntimeError> {
        self.restore_trash_entries_blocking(request)
    }

    pub fn restore_trash_entries_blocking(
        &self,
        mut request: TrashBatchRestoreRequest,
    ) -> Result<TrashBatchResult, RuntimeError> {
        let repository = self.repository()?;
        let requested = request.ids.len();
        let trash_root = self.paths().data_dir.join("trash");
        let mut entries = HashMap::new();
        for id in &request.ids {
            if entries.contains_key(id) {
                continue;
            }
            if let Some(entry) = repository.get_trash_entry(id)? {
                if is_local_payload(&entry)
                    && fs::symlink_metadata(&entry.original_path).is_ok()
                    && !request
                        .occupied_paths
                        .iter()
                        .any(|path| path == &entry.original_path)
                {
                    request.occupied_paths.push(entry.original_path.clone());
                }
                entries.insert(id.clone(), entry);
            }
        }
        let mut result = repository.restore_trash_entries(request)?;
        let mut successes = Vec::new();
        let mut failures = Vec::new();
        for success in result.succeeded {
            let Some(entry) = entries.get(&success.id).cloned() else {
                successes.push(success);
                continue;
            };
            if !is_local_payload(&entry) {
                successes.push(success);
                continue;
            }
            let Some(destination) = success.destination_path.as_deref() else {
                successes.push(success);
                continue;
            };
            match restore_local_payload(&trash_root, &entry, destination) {
                Ok(()) => successes.push(success),
                Err((code, message)) => {
                    restore_entry_metadata(&repository, entry)?;
                    failures.push(TrashBatchFailure {
                        id: Some(success.id),
                        code,
                        message: message.to_owned(),
                    });
                }
            }
        }
        result.requested = requested;
        result.succeeded = successes;
        result.failed.extend(failures);
        Ok(result)
    }

    pub async fn delete_trash_entries(
        &self,
        request: TrashBatchDeleteRequest,
    ) -> Result<TrashBatchResult, RuntimeError> {
        self.delete_trash_entries_blocking(request)
    }

    pub fn delete_trash_entries_blocking(
        &self,
        request: TrashBatchDeleteRequest,
    ) -> Result<TrashBatchResult, RuntimeError> {
        request.validate()?;
        let repository = self.repository()?;
        let requested = request.ids.len();
        let trash_root = self.paths().data_dir.join("trash");
        let mut entries = HashMap::new();
        for id in &request.ids {
            if !entries.contains_key(id)
                && let Some(entry) = repository.get_trash_entry(id)?
            {
                entries.insert(id.clone(), entry);
            }
        }
        let mut payload_failures = Vec::new();
        let mut failed_ids = HashSet::new();
        let mut processed = HashSet::new();
        for id in &request.ids {
            if !processed.insert(id.clone()) {
                continue;
            }
            let Some(entry) = entries.get(id) else {
                continue;
            };
            if !is_local_payload(entry) {
                continue;
            }
            if let TrashDeletePolicy::ExpiredOnly { now } = request.policy
                && !entry.is_expired(now)
            {
                continue;
            }
            if let Err((code, message)) = remove_local_payload(&trash_root, entry) {
                failed_ids.insert(id.clone());
                payload_failures.push(TrashBatchFailure {
                    id: Some(id.clone()),
                    code,
                    message: message.to_owned(),
                });
            }
        }
        let filtered_ids = request
            .ids
            .iter()
            .filter(|id| !failed_ids.contains(*id))
            .cloned()
            .collect::<Vec<_>>();
        let mut result = repository.delete_trash_entries(TrashBatchDeleteRequest {
            ids: filtered_ids,
            policy: request.policy,
        })?;
        for success in &result.succeeded {
            if let Some(entry) = entries.get(&success.id)
                && let Some(note_id) = note_id_from_trash_entry(entry)
            {
                repository.delete_note(&note_id)?;
            }
        }
        result.requested = requested;
        result.failed.extend(payload_failures);
        Ok(result)
    }

    pub async fn cleanup_expired_trash(&self) -> Result<TrashBatchResult, RuntimeError> {
        self.cleanup_expired_trash_at(now_ms()).await
    }

    pub async fn cleanup_expired_trash_at(
        &self,
        now: i64,
    ) -> Result<TrashBatchResult, RuntimeError> {
        self.cleanup_expired_trash_blocking_at(now)
    }

    pub fn cleanup_expired_trash_blocking(&self) -> Result<TrashBatchResult, RuntimeError> {
        self.cleanup_expired_trash_blocking_at(now_ms())
    }

    pub fn cleanup_expired_trash_blocking_at(
        &self,
        now: i64,
    ) -> Result<TrashBatchResult, RuntimeError> {
        if now <= 0 {
            return Err(RuntimeError::InvalidArgument(
                "清理时间必须为正数".to_owned(),
            ));
        }
        let repository = self.repository()?;
        let trash_root = self.paths().data_dir.join("trash");
        let expired = repository
            .list_trash(&TrashQuery::default())?
            .into_iter()
            .filter(|entry| entry.is_expired(now))
            .collect::<Vec<_>>();
        let mut ids = Vec::new();
        let mut failures = Vec::new();
        for entry in &expired {
            if is_local_payload(entry)
                && let Err((code, message)) = remove_local_payload(&trash_root, entry)
            {
                failures.push(TrashBatchFailure {
                    id: Some(entry.id.clone()),
                    code,
                    message: message.to_owned(),
                });
                continue;
            }
            ids.push(entry.id.clone());
        }
        let mut result = repository.delete_trash_entries(TrashBatchDeleteRequest {
            ids,
            policy: TrashDeletePolicy::ExpiredOnly { now },
        })?;
        for success in &result.succeeded {
            if let Some(entry) = expired.iter().find(|entry| entry.id == success.id)
                && let Some(note_id) = note_id_from_trash_entry(entry)
            {
                repository.delete_note(&note_id)?;
            }
        }
        result.requested = expired.len();
        result.failed.extend(failures);
        Ok(result)
    }

    pub async fn enforce_trash_policy(&self) -> Result<TrashBatchResult, RuntimeError> {
        self.enforce_trash_policy_at(now_ms()).await
    }

    pub async fn enforce_trash_policy_at(
        &self,
        now: i64,
    ) -> Result<TrashBatchResult, RuntimeError> {
        self.enforce_trash_policy_blocking_at(now)
    }

    pub fn enforce_trash_policy_blocking(&self) -> Result<TrashBatchResult, RuntimeError> {
        self.enforce_trash_policy_blocking_at(now_ms())
    }

    pub fn enforce_trash_policy_blocking_at(
        &self,
        now: i64,
    ) -> Result<TrashBatchResult, RuntimeError> {
        if now <= 0 {
            return Err(RuntimeError::InvalidArgument(
                "清理时间必须为正数".to_owned(),
            ));
        }
        let repository = self.repository()?;
        let trash_root = self.paths().data_dir.join("trash");
        let entries = repository
            .list_trash(&TrashQuery::default())?
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect::<HashMap<_, _>>();
        let mut result = repository.enforce_trash_policy(now)?;
        let mut failures = Vec::new();
        for success in &result.succeeded {
            if let Some(entry) = entries.get(&success.id)
                && is_local_payload(entry)
                && let Err((code, message)) = remove_local_payload(&trash_root, entry)
            {
                failures.push(TrashBatchFailure {
                    id: Some(success.id.clone()),
                    code,
                    message: message.to_owned(),
                });
            } else if let Some(entry) = entries.get(&success.id)
                && let Some(note_id) = note_id_from_trash_entry(entry)
            {
                repository.delete_note(&note_id)?;
            }
        }
        result.requested = result.succeeded.len() + failures.len();
        result.failed.extend(failures);
        Ok(result)
    }

    pub async fn trash_policy(&self) -> Result<TrashPolicy, RuntimeError> {
        Ok(self.repository()?.trash_policy()?)
    }

    pub fn trash_policy_blocking(&self) -> Result<TrashPolicy, RuntimeError> {
        Ok(self.repository()?.trash_policy()?)
    }

    pub async fn save_trash_policy(
        &self,
        policy: TrashPolicy,
    ) -> Result<TrashPolicy, RuntimeError> {
        self.save_trash_policy_blocking(policy)
    }

    pub fn save_trash_policy_blocking(
        &self,
        policy: TrashPolicy,
    ) -> Result<TrashPolicy, RuntimeError> {
        Ok(self.repository()?.save_trash_policy(policy, now_ms())?)
    }

    pub async fn trash_usage(&self) -> Result<TrashUsage, RuntimeError> {
        self.trash_usage_blocking()
    }

    pub fn trash_usage_blocking(&self) -> Result<TrashUsage, RuntimeError> {
        let now = now_ms();
        let entries = self.repository()?.list_trash(&TrashQuery::default())?;
        Ok(TrashUsage {
            entry_count: u64::try_from(entries.len()).unwrap_or(u64::MAX),
            total_bytes: entries
                .iter()
                .fold(0_u64, |total, entry| total.saturating_add(entry.size_bytes)),
            expired_count: u64::try_from(
                entries.iter().filter(|entry| entry.is_expired(now)).count(),
            )
            .unwrap_or(u64::MAX),
        })
    }
}

fn is_local_payload(entry: &TrashEntry) -> bool {
    entry.source_node_id.is_none() && matches!(entry.kind, TrashKind::File | TrashKind::Directory)
}

fn restore_entry_metadata(
    repository: &orbit_storage::SqliteWorkspace,
    entry: TrashEntry,
) -> Result<(), RuntimeError> {
    let result = repository.add_trash_entries(TrashBatchAddRequest {
        entries: vec![entry],
    })?;
    if result.is_complete_success() {
        Ok(())
    } else {
        Err(RuntimeError::Internal(
            "恢复失败后无法回写回收站元数据".to_owned(),
        ))
    }
}

fn validate_local_source(
    source: &Path,
    data_dir: &Path,
    trash_root: &Path,
) -> Result<(PathBuf, TrashKind, u64), RuntimeError> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|error| RuntimeError::io("检查待删除路径", source, error))?;
    if metadata.file_type().is_symlink() {
        return Err(RuntimeError::InvalidPath {
            path: source.to_path_buf(),
            reason: "不允许移动符号链接".to_owned(),
        });
    }
    let canonical = fs::canonicalize(source)
        .map_err(|error| RuntimeError::io("解析待删除路径", source, error))?;
    if canonical.parent().is_none() {
        return Err(RuntimeError::InvalidPath {
            path: canonical,
            reason: "不允许移动根目录".to_owned(),
        });
    }
    let canonical_data = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let canonical_trash = fs::canonicalize(trash_root).unwrap_or_else(|_| trash_root.to_path_buf());
    if canonical == canonical_data
        || canonical.starts_with(&canonical_data)
        || canonical_data.starts_with(&canonical)
        || canonical.starts_with(&canonical_trash)
        || canonical_trash.starts_with(&canonical)
    {
        return Err(RuntimeError::InvalidPath {
            path: canonical,
            reason: "不能移动工作区数据目录或其父目录".to_owned(),
        });
    }
    validate_trash_restore_destination(&canonical.to_string_lossy())?;
    let mut budget = PayloadBudget::default();
    let (kind, size) = scan_payload(&canonical, 0, &mut budget)?;
    Ok((canonical, kind, size))
}

#[derive(Default)]
struct PayloadBudget {
    entries: usize,
    bytes: u64,
}

fn scan_payload(
    path: &Path,
    depth: usize,
    budget: &mut PayloadBudget,
) -> Result<(TrashKind, u64), RuntimeError> {
    if depth > LOCAL_TRASH_MAX_DEPTH {
        return Err(RuntimeError::InvalidArgument(
            "目录层级过深，无法移入回收站".to_owned(),
        ));
    }
    budget.entries = budget.entries.saturating_add(1);
    if budget.entries > LOCAL_TRASH_MAX_ENTRIES {
        return Err(RuntimeError::InvalidArgument(
            "文件数量超过回收站限制".to_owned(),
        ));
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| RuntimeError::io("检查回收站内容", path, error))?;
    if metadata.file_type().is_symlink() {
        return Err(RuntimeError::InvalidPath {
            path: path.to_path_buf(),
            reason: "不允许移动包含符号链接的内容".to_owned(),
        });
    }
    if metadata.is_file() {
        budget.bytes = budget.bytes.saturating_add(metadata.len());
        if budget.bytes > LOCAL_TRASH_MAX_BYTES {
            return Err(RuntimeError::InvalidArgument(
                "回收站内容超过 2 GiB 限制".to_owned(),
            ));
        }
        return Ok((TrashKind::File, metadata.len()));
    }
    if !metadata.is_dir() {
        return Err(RuntimeError::InvalidPath {
            path: path.to_path_buf(),
            reason: "不支持的本地文件类型".to_owned(),
        });
    }
    let mut total = 0_u64;
    let directory =
        fs::read_dir(path).map_err(|error| RuntimeError::io("读取待删除目录", path, error))?;
    for entry in directory {
        let entry = entry.map_err(|error| RuntimeError::io("读取待删除目录项", path, error))?;
        let (_, size) = scan_payload(&entry.path(), depth + 1, budget)?;
        total = total.saturating_add(size);
    }
    Ok((TrashKind::Directory, total))
}

fn ensure_private_directory(path: &Path) -> Result<(), RuntimeError> {
    fs::create_dir_all(path).map_err(|error| RuntimeError::io("创建回收站目录", path, error))?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| RuntimeError::io("检查回收站目录", path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(RuntimeError::InvalidPath {
            path: path.to_path_buf(),
            reason: "回收站目录不是普通目录".to_owned(),
        });
    }
    orbit_storage::restrict_private_path(path, true)
        .map_err(|error| RuntimeError::io("限制回收站目录权限", path, error))
}

fn payload_path(trash_root: &Path, entry: &TrashEntry) -> Result<PathBuf, RuntimeError> {
    let relative = orbit_domain::normalize_trash_relative_path(&entry.stored_relative_path)?;
    Ok(trash_root.join(relative))
}

fn restore_local_payload(
    trash_root: &Path,
    entry: &TrashEntry,
    destination: &str,
) -> Result<(), (TrashBatchErrorCode, &'static str)> {
    let destination = validate_trash_restore_destination(destination)
        .map_err(|_| (TrashBatchErrorCode::InvalidPath, "恢复目标路径无效"))?;
    let destination = PathBuf::from(destination);
    let source = payload_path(trash_root, entry)
        .map_err(|_| (TrashBatchErrorCode::InvalidPath, "回收站存储路径无效"))?;
    let metadata = fs::symlink_metadata(&source).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            (TrashBatchErrorCode::NotFound, "回收站文件不存在")
        } else {
            (TrashBatchErrorCode::Storage, "无法读取回收站文件")
        }
    })?;
    if metadata.file_type().is_symlink() {
        return Err((TrashBatchErrorCode::InvalidPath, "回收站文件是符号链接"));
    }
    let mut budget = PayloadBudget::default();
    scan_payload(&source, 0, &mut budget)
        .map_err(|_| (TrashBatchErrorCode::InvalidPath, "回收站内容不安全"))?;
    if fs::symlink_metadata(&destination).is_ok() {
        return Err((TrashBatchErrorCode::Conflict, "恢复目标已存在"));
    }
    ensure_restore_parent(&destination)
        .map_err(|_| (TrashBatchErrorCode::InvalidPath, "恢复目标父目录不安全"))?;
    move_local_payload(&source, &destination)
        .map_err(|_| (TrashBatchErrorCode::Storage, "无法移动回收站文件"))
}

fn ensure_restore_parent(destination: &Path) -> Result<(), RuntimeError> {
    let Some(parent) = destination.parent() else {
        return Err(RuntimeError::InvalidArgument(
            "恢复目标缺少父目录".to_owned(),
        ));
    };
    let mut existing = parent;
    loop {
        match fs::symlink_metadata(existing) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(RuntimeError::InvalidPath {
                        path: existing.to_path_buf(),
                        reason: "恢复目标父目录无效".to_owned(),
                    });
                }
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let Some(next) = existing.parent() else {
                    break;
                };
                existing = next;
            }
            Err(error) => return Err(RuntimeError::io("检查恢复目标父目录", existing, error)),
        }
    }
    fs::create_dir_all(parent).map_err(|error| RuntimeError::io("创建恢复目标目录", parent, error))
}

fn remove_local_payload(
    trash_root: &Path,
    entry: &TrashEntry,
) -> Result<(), (TrashBatchErrorCode, &'static str)> {
    let payload = payload_path(trash_root, entry)
        .map_err(|_| (TrashBatchErrorCode::InvalidPath, "回收站存储路径无效"))?;
    let metadata = match fs::symlink_metadata(&payload) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err((TrashBatchErrorCode::Storage, "无法读取回收站文件")),
    };
    if metadata.file_type().is_symlink() {
        return Err((TrashBatchErrorCode::InvalidPath, "回收站文件是符号链接"));
    }
    let mut budget = PayloadBudget::default();
    scan_payload(&payload, 0, &mut budget)
        .map_err(|_| (TrashBatchErrorCode::InvalidPath, "回收站内容不安全"))?;
    if metadata.is_dir() {
        fs::remove_dir_all(&payload)
            .map_err(|_| (TrashBatchErrorCode::Storage, "无法永久删除回收站目录"))
    } else {
        fs::remove_file(&payload)
            .map_err(|_| (TrashBatchErrorCode::Storage, "无法永久删除回收站文件"))
    }
}

fn move_local_payload(source: &Path, destination: &Path) -> Result<(), RuntimeError> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| RuntimeError::io("创建回收站目标目录", parent, error))?;
    }
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            let mut budget = PayloadBudget::default();
            scan_payload(source, 0, &mut budget)?;
            if let Err(error) = copy_local_payload(source, destination) {
                let _ = remove_any_payload(destination);
                return Err(error);
            }
            if let Err(error) = remove_any_payload(source) {
                let _ = remove_any_payload(destination);
                return Err(error);
            }
            Ok(())
        }
        Err(error) => Err(RuntimeError::io("移动回收站文件", source, error)),
    }
}

fn copy_local_payload(source: &Path, destination: &Path) -> Result<(), RuntimeError> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|error| RuntimeError::io("检查源文件", source, error))?;
    if metadata.is_dir() {
        fs::create_dir_all(destination)
            .map_err(|error| RuntimeError::io("创建目标目录", destination, error))?;
        for entry in
            fs::read_dir(source).map_err(|error| RuntimeError::io("读取源目录", source, error))?
        {
            let entry = entry.map_err(|error| RuntimeError::io("读取源目录项", source, error))?;
            copy_local_payload(&entry.path(), &destination.join(entry.file_name()))?;
        }
    } else {
        fs::copy(source, destination)
            .map_err(|error| RuntimeError::io("复制回收站文件", source, error))?;
    }
    Ok(())
}

fn remove_any_payload(path: &Path) -> Result<(), RuntimeError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(RuntimeError::io("检查待清理路径", path, error)),
    };
    if metadata.is_dir() {
        fs::remove_dir_all(path).map_err(|error| RuntimeError::io("清理目标目录", path, error))
    } else {
        fs::remove_file(path).map_err(|error| RuntimeError::io("清理目标文件", path, error))
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

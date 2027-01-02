use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use orbit_domain::note::{
    NOTE_EXPORT_MAX_BYTES, NOTE_MARKDOWN_IMPORT_MAX_BYTES, NoteDraft, NoteFolderDeleteSummary,
    export_note_markdown, export_notes_json, export_notes_markdown, note_folder_path,
    parse_markdown_import,
};
use orbit_domain::{
    MachineId, Note, NoteFolder, NoteFolderId, NoteId, NoteInput, NoteQuery, NoteUpdate,
    OrbitError, TrashBatchAddRequest, TrashEntry, TrashId, TrashKind, TrashQuery,
};
use orbit_storage::SqliteWorkspace;
use serde::{Deserialize, Serialize};

use crate::{NativeRuntime, RuntimeError};

const NOTE_TRASH_PREFIX: &str = "notes/";
const NOTE_DRAFT_DIRECTORY: &str = "note-drafts";
const NOTE_DRAFT_VERSION: u32 = 1;
const NOTE_DRAFT_EXTENSION: &str = ".draft";
const MAX_NOTE_DRAFT_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_NOTE_DRAFT_FILES: usize = 256;
const MAX_NOTE_DRAFT_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

static NOTE_DRAFT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
struct NoteDraftEnvelope {
    version: u32,
    draft: NoteDraft,
}

impl NativeRuntime {
    pub async fn list_note_folders(&self) -> Result<Vec<NoteFolder>, RuntimeError> {
        Ok(self.repository()?.list_note_folders()?)
    }

    pub fn list_note_folders_blocking(&self) -> Result<Vec<NoteFolder>, RuntimeError> {
        Ok(self.repository()?.list_note_folders()?)
    }

    pub async fn create_note_folder(
        &self,
        name: &str,
        parent_id: Option<NoteFolderId>,
        position: i64,
    ) -> Result<NoteFolder, RuntimeError> {
        Ok(self
            .repository()?
            .create_note_folder(name, parent_id, position, now_ms())?)
    }

    pub fn create_note_folder_blocking(
        &self,
        name: &str,
        parent_id: Option<NoteFolderId>,
        position: i64,
    ) -> Result<NoteFolder, RuntimeError> {
        Ok(self
            .repository()?
            .create_note_folder(name, parent_id, position, now_ms())?)
    }

    pub async fn update_note_folder(
        &self,
        id: &NoteFolderId,
        name: Option<&str>,
        parent_id: Option<Option<NoteFolderId>>,
        position: Option<i64>,
    ) -> Result<NoteFolder, RuntimeError> {
        Ok(self
            .repository()?
            .update_note_folder(id, name, parent_id, position, now_ms())?)
    }

    pub fn update_note_folder_blocking(
        &self,
        id: &NoteFolderId,
        name: Option<&str>,
        parent_id: Option<Option<NoteFolderId>>,
        position: Option<i64>,
    ) -> Result<NoteFolder, RuntimeError> {
        Ok(self
            .repository()?
            .update_note_folder(id, name, parent_id, position, now_ms())?)
    }

    pub async fn delete_note_folder(&self, id: &NoteFolderId) -> Result<bool, RuntimeError> {
        Ok(self.repository()?.delete_note_folder(id, now_ms())?)
    }

    pub fn delete_note_folder_blocking(&self, id: &NoteFolderId) -> Result<bool, RuntimeError> {
        Ok(self.repository()?.delete_note_folder(id, now_ms())?)
    }

    pub fn delete_note_folder_with_summary_blocking(
        &self,
        id: &NoteFolderId,
    ) -> Result<NoteFolderDeleteSummary, RuntimeError> {
        Ok(self
            .repository()?
            .delete_note_folder_with_summary(id, now_ms())?)
    }

    pub fn export_notes_markdown_blocking(
        &self,
        note_ids: Option<&[NoteId]>,
        destination: &Path,
    ) -> Result<PathBuf, RuntimeError> {
        let destination = self.validate_export_destination(destination)?;
        let (notes, folders) = self.export_note_snapshot(note_ids)?;
        let content = if note_ids.is_some() && notes.len() == 1 {
            let folder_path = notes[0]
                .folder_id
                .as_ref()
                .and_then(|folder_id| note_folder_path(&folders, folder_id));
            export_note_markdown(&notes[0], folder_path.as_deref())
        } else {
            export_notes_markdown(&notes, &folders, now_ms())
        };
        write_note_export(&destination, &content)
    }

    pub fn export_notes_json_blocking(
        &self,
        note_ids: Option<&[NoteId]>,
        destination: &Path,
    ) -> Result<PathBuf, RuntimeError> {
        let destination = self.validate_export_destination(destination)?;
        let (notes, folders) = self.export_note_snapshot(note_ids)?;
        let content = export_notes_json(&notes, &folders, now_ms())?;
        write_note_export(&destination, &content)
    }

    pub fn import_note_markdown_blocking(
        &self,
        source: &Path,
        fallback_folder_id: Option<&NoteFolderId>,
    ) -> Result<Note, RuntimeError> {
        let repository = self.repository()?;
        let source = validate_note_import_source(source)?;
        let bytes = read_bounded_regular_file(
            &source,
            NOTE_MARKDOWN_IMPORT_MAX_BYTES,
            "读取 Markdown 导入文件",
        )?;
        let content = String::from_utf8(bytes).map_err(|_| {
            RuntimeError::InvalidArgument("导入文件不是有效的 UTF-8 Markdown 文本".to_owned())
        })?;
        let mut imported = parse_markdown_import(&content)?;
        let folders = repository.list_note_folders()?;
        imported.input.folder_id = resolve_import_folder(
            &folders,
            imported.folder_id.as_ref(),
            imported.folder_path.as_deref(),
            fallback_folder_id,
        );
        Ok(repository.create_note(imported.input, now_ms())?)
    }

    pub fn save_note_draft_blocking(&self, draft: &NoteDraft) -> Result<(), RuntimeError> {
        draft.validate()?;
        let codec = self.ai_codec()?;
        let directory = self.prepare_note_draft_directory()?;
        let path = note_draft_path(&directory, &draft.draft_id);
        validate_draft_target(&path)?;
        if !path.exists() && count_draft_files(&directory)? >= MAX_NOTE_DRAFT_FILES {
            return Err(RuntimeError::InvalidArgument(format!(
                "最多保留 {MAX_NOTE_DRAFT_FILES} 份未保存草稿"
            )));
        }
        let serialized = serde_json::to_string(&NoteDraftEnvelope {
            version: NOTE_DRAFT_VERSION,
            draft: draft.clone(),
        })
        .map_err(|error| RuntimeError::Internal(format!("NOTE_DRAFT_ENCODE: {error}")))?;
        let encrypted = codec.encrypt(&serialized)?;
        if encrypted.len() > usize::try_from(MAX_NOTE_DRAFT_FILE_BYTES).unwrap_or(usize::MAX) {
            return Err(RuntimeError::InvalidArgument(
                "加密后的笔记草稿超过大小上限".to_owned(),
            ));
        }
        write_atomic_private_file(&directory, &path, encrypted.as_bytes())?;
        Ok(())
    }

    pub fn list_note_drafts_blocking(&self) -> Result<Vec<NoteDraft>, RuntimeError> {
        let codec = self.ai_codec()?;
        let directory = self.paths().data_dir.join(NOTE_DRAFT_DIRECTORY);
        let metadata = match fs::symlink_metadata(&directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(RuntimeError::io("检查笔记草稿目录", &directory, error)),
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(RuntimeError::invalid_path(
                &directory,
                "笔记草稿位置不是普通目录",
            ));
        }

        let mut entries = fs::read_dir(&directory)
            .map_err(|error| RuntimeError::io("读取笔记草稿目录", &directory, error))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| RuntimeError::io("读取笔记草稿目录", &directory, error))?;
        entries.sort_by_key(|entry| entry.file_name());
        let mut drafts = Vec::new();
        let mut total_bytes = 0_u64;
        for entry in entries {
            let path = entry.path();
            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else {
                continue;
            };
            if !file_name.ends_with(NOTE_DRAFT_EXTENSION) {
                continue;
            }
            if drafts.len() >= MAX_NOTE_DRAFT_FILES {
                return Err(RuntimeError::InvalidArgument(format!(
                    "笔记草稿数量超过上限 {MAX_NOTE_DRAFT_FILES}"
                )));
            }
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| RuntimeError::io("检查笔记草稿", &path, error))?;
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(RuntimeError::invalid_path(&path, "笔记草稿不是普通文件"));
            }
            total_bytes = total_bytes.saturating_add(metadata.len());
            if total_bytes > MAX_NOTE_DRAFT_TOTAL_BYTES {
                return Err(RuntimeError::InvalidArgument(
                    "笔记草稿总大小超过安全上限".to_owned(),
                ));
            }
            let encrypted = read_bounded_regular_file(
                &path,
                usize::try_from(MAX_NOTE_DRAFT_FILE_BYTES).unwrap_or(usize::MAX),
                "读取笔记草稿",
            )?;
            let encrypted = String::from_utf8(encrypted)
                .map_err(|_| RuntimeError::Internal("NOTE_DRAFT_CORRUPT_ENCODING".to_owned()))?;
            let plaintext = codec.decrypt(&encrypted).map_err(|error| {
                RuntimeError::Internal(format!("NOTE_DRAFT_DECRYPT: {}", error.code()))
            })?;
            let envelope: NoteDraftEnvelope = serde_json::from_str(&plaintext)
                .map_err(|_| RuntimeError::Internal("NOTE_DRAFT_CORRUPT_JSON".to_owned()))?;
            if envelope.version != NOTE_DRAFT_VERSION {
                return Err(RuntimeError::InvalidArgument(
                    "笔记草稿版本不受支持".to_owned(),
                ));
            }
            envelope.draft.validate()?;
            drafts.push(envelope.draft);
        }
        drafts.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.draft_id.cmp(&right.draft_id))
        });
        Ok(drafts)
    }

    pub fn delete_note_draft_blocking(&self, draft_id: &str) -> Result<bool, RuntimeError> {
        let _codec = self.ai_codec()?;
        validate_draft_id(draft_id)?;
        let directory = self.paths().data_dir.join(NOTE_DRAFT_DIRECTORY);
        let metadata = match fs::symlink_metadata(&directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(RuntimeError::io("检查笔记草稿目录", &directory, error)),
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(RuntimeError::invalid_path(
                &directory,
                "笔记草稿位置不是普通目录",
            ));
        }
        let path = note_draft_path(&directory, draft_id);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(RuntimeError::io("检查笔记草稿", &path, error)),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(RuntimeError::invalid_path(&path, "笔记草稿不是普通文件"));
        }
        fs::remove_file(&path).map_err(|error| RuntimeError::io("删除笔记草稿", &path, error))?;
        Ok(true)
    }

    pub async fn list_notes(&self, query: &NoteQuery) -> Result<Vec<Note>, RuntimeError> {
        let repository = self.repository()?;
        let trashed = trashed_note_ids(&repository)?;
        Ok(repository
            .list_notes(query)?
            .into_iter()
            .filter(|note| !trashed.contains(note.id.as_str()))
            .collect())
    }

    pub fn list_notes_blocking(&self, query: &NoteQuery) -> Result<Vec<Note>, RuntimeError> {
        let repository = self.repository()?;
        let trashed = trashed_note_ids(&repository)?;
        Ok(repository
            .list_notes(query)?
            .into_iter()
            .filter(|note| !trashed.contains(note.id.as_str()))
            .collect())
    }

    pub async fn get_note(&self, id: &NoteId) -> Result<Option<Note>, RuntimeError> {
        Ok(self.repository()?.get_note(id)?)
    }

    pub fn get_note_blocking(&self, id: &NoteId) -> Result<Option<Note>, RuntimeError> {
        Ok(self.repository()?.get_note(id)?)
    }

    pub async fn create_note(&self, mut input: NoteInput) -> Result<Note, RuntimeError> {
        if input.position == 0 {
            input.position =
                i64::try_from(self.repository()?.list_notes(&NoteQuery::default())?.len())
                    .unwrap_or(i64::MAX);
        }
        Ok(self.repository()?.create_note(input, now_ms())?)
    }

    pub fn create_note_blocking(&self, mut input: NoteInput) -> Result<Note, RuntimeError> {
        if input.position == 0 {
            input.position =
                i64::try_from(self.repository()?.list_notes(&NoteQuery::default())?.len())
                    .unwrap_or(i64::MAX);
        }
        Ok(self.repository()?.create_note(input, now_ms())?)
    }

    pub async fn update_note(&self, id: &NoteId, update: NoteUpdate) -> Result<Note, RuntimeError> {
        Ok(self.repository()?.update_note(id, update, now_ms())?)
    }

    pub fn update_note_blocking(
        &self,
        id: &NoteId,
        update: NoteUpdate,
    ) -> Result<Note, RuntimeError> {
        Ok(self.repository()?.update_note(id, update, now_ms())?)
    }

    pub async fn mark_note_viewed(&self, id: &NoteId) -> Result<Note, RuntimeError> {
        Ok(self.repository()?.mark_note_viewed(id, now_ms())?)
    }

    pub fn mark_note_viewed_blocking(&self, id: &NoteId) -> Result<Note, RuntimeError> {
        Ok(self.repository()?.mark_note_viewed(id, now_ms())?)
    }

    pub async fn delete_note(&self, id: &NoteId) -> Result<bool, RuntimeError> {
        Ok(self.repository()?.delete_note(id)?)
    }

    pub fn delete_note_blocking(&self, id: &NoteId) -> Result<bool, RuntimeError> {
        Ok(self.repository()?.delete_note(id)?)
    }

    pub async fn move_note_to_trash(&self, id: &NoteId) -> Result<TrashEntry, RuntimeError> {
        self.move_note_to_trash_at(id, now_ms())
    }

    pub fn move_note_to_trash_blocking(&self, id: &NoteId) -> Result<TrashEntry, RuntimeError> {
        self.move_note_to_trash_at(id, now_ms())
    }

    fn move_note_to_trash_at(&self, id: &NoteId, now: i64) -> Result<TrashEntry, RuntimeError> {
        let repository = self.repository()?;
        let note = repository
            .get_note(id)?
            .ok_or_else(|| OrbitError::not_found("笔记", id.as_str()))?;
        let relative = note_trash_relative_path(id);
        if repository
            .list_trash(&TrashQuery {
                kinds: vec![TrashKind::Note],
                ..TrashQuery::default()
            })?
            .iter()
            .any(|entry| entry.original_path == relative)
        {
            return Err(RuntimeError::InvalidArgument("笔记已在回收站中".to_owned()));
        }
        let source_node_id = if note.host_id.trim().is_empty() {
            None
        } else {
            Some(MachineId::parse(note.host_id.clone())?)
        };
        let entry = TrashEntry::new(
            TrashId::generate(),
            TrashKind::Note,
            relative.clone(),
            relative,
            u64::try_from(note.body.expose().len()).unwrap_or(u64::MAX),
            now,
            None,
            source_node_id,
            &note.tags,
            note.title.clone(),
        )?;
        let result = repository.add_trash_entries(TrashBatchAddRequest {
            entries: vec![entry.clone()],
        })?;
        if result.is_complete_success() {
            Ok(entry)
        } else {
            Err(RuntimeError::InvalidArgument(
                "无法将笔记移入回收站".to_owned(),
            ))
        }
    }

    fn export_note_snapshot(
        &self,
        note_ids: Option<&[NoteId]>,
    ) -> Result<(Vec<Note>, Vec<NoteFolder>), RuntimeError> {
        let repository = self.repository()?;
        let folders = repository.list_note_folders()?;
        let trashed = trashed_note_ids(&repository)?;
        let visible = repository
            .list_notes(&NoteQuery::default())?
            .into_iter()
            .filter(|note| !trashed.contains(note.id.as_str()))
            .collect::<Vec<_>>();
        let notes = match note_ids {
            None => visible,
            Some(ids) => {
                let mut selected = Vec::with_capacity(ids.len());
                for id in ids {
                    let note = visible
                        .iter()
                        .find(|note| &note.id == id)
                        .cloned()
                        .ok_or_else(|| OrbitError::not_found("笔记", id.as_str()))?;
                    if !selected
                        .iter()
                        .any(|existing: &Note| existing.id == note.id)
                    {
                        selected.push(note);
                    }
                }
                selected
            }
        };
        if notes.is_empty() {
            return Err(RuntimeError::InvalidArgument("没有可导出的笔记".to_owned()));
        }
        Ok((notes, folders))
    }

    fn validate_export_destination(&self, destination: &Path) -> Result<PathBuf, RuntimeError> {
        let file_name = validate_explicit_file_path(destination, "导出目标")?;
        let parent = destination
            .parent()
            .ok_or_else(|| RuntimeError::invalid_path(destination, "导出目标缺少父目录"))?;
        let parent_metadata = fs::symlink_metadata(parent).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                RuntimeError::invalid_path(parent, "导出目录不存在")
            } else {
                RuntimeError::io("检查导出目录", parent, error)
            }
        })?;
        if parent_metadata.file_type().is_symlink() || !parent_metadata.is_dir() {
            return Err(RuntimeError::invalid_path(parent, "导出位置不是普通目录"));
        }
        let canonical_parent = fs::canonicalize(parent)
            .map_err(|error| RuntimeError::io("解析导出目录", parent, error))?;
        let canonical_destination = canonical_parent.join(file_name);
        if let Ok(data_directory) = fs::canonicalize(&self.paths().data_dir)
            && canonical_destination.starts_with(data_directory)
        {
            return Err(RuntimeError::invalid_path(
                destination,
                "不能覆盖或导出到 OrbitDesk 数据目录",
            ));
        }
        match fs::symlink_metadata(&canonical_destination) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(RuntimeError::invalid_path(
                    destination,
                    "导出目标不是普通文件",
                ));
            }
            Ok(_) => {
                return Err(RuntimeError::InvalidArgument(format!(
                    "导出目标已存在，拒绝覆盖: {}",
                    canonical_destination.display()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(RuntimeError::io(
                    "检查导出目标",
                    &canonical_destination,
                    error,
                ));
            }
        }
        Ok(canonical_destination)
    }

    fn prepare_note_draft_directory(&self) -> Result<PathBuf, RuntimeError> {
        let directory = self.paths().data_dir.join(NOTE_DRAFT_DIRECTORY);
        match fs::symlink_metadata(&directory) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(RuntimeError::invalid_path(
                        &directory,
                        "笔记草稿位置不是普通目录",
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir_all(&directory)
                    .map_err(|error| RuntimeError::io("创建笔记草稿目录", &directory, error))?;
            }
            Err(error) => {
                return Err(RuntimeError::io("检查笔记草稿目录", &directory, error));
            }
        }
        orbit_storage::restrict_private_path(&directory, true)
            .map_err(|error| RuntimeError::io("限制笔记草稿目录权限", &directory, error))?;
        Ok(directory)
    }
}

fn validate_explicit_file_path(path: &Path, label: &str) -> Result<OsString, RuntimeError> {
    if !path.is_absolute() {
        return Err(RuntimeError::invalid_path(
            path,
            format!("{label}必须为绝对路径"),
        ));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(RuntimeError::invalid_path(
            path,
            format!("{label}不能包含上级目录片段"),
        ));
    }
    path.file_name()
        .filter(|name| !name.is_empty())
        .map(|name| name.to_os_string())
        .ok_or_else(|| RuntimeError::invalid_path(path, format!("{label}缺少文件名")))
}

fn validate_note_import_source(source: &Path) -> Result<PathBuf, RuntimeError> {
    validate_explicit_file_path(source, "Markdown 导入文件")?;
    let metadata = fs::symlink_metadata(source).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            RuntimeError::invalid_path(source, "Markdown 导入文件不存在")
        } else {
            RuntimeError::io("检查 Markdown 导入文件", source, error)
        }
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(RuntimeError::invalid_path(
            source,
            "Markdown 导入文件不是普通文件",
        ));
    }
    if metadata.len() > NOTE_MARKDOWN_IMPORT_MAX_BYTES as u64 {
        return Err(RuntimeError::InvalidArgument(format!(
            "Markdown 导入文件不能超过 {} MiB",
            NOTE_MARKDOWN_IMPORT_MAX_BYTES / (1024 * 1024)
        )));
    }
    fs::canonicalize(source)
        .map_err(|error| RuntimeError::io("解析 Markdown 导入文件", source, error))
}

fn read_bounded_regular_file(
    path: &Path,
    max_bytes: usize,
    action: &'static str,
) -> Result<Vec<u8>, RuntimeError> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| RuntimeError::io(action, path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(RuntimeError::invalid_path(path, "不是普通文件"));
    }
    if metadata.len() > max_bytes as u64 {
        return Err(RuntimeError::InvalidArgument(format!(
            "{} 超过 {} 字节上限",
            path.display(),
            max_bytes
        )));
    }
    let file = fs::File::open(path).map_err(|error| RuntimeError::io(action, path, error))?;
    let mut bytes = Vec::new();
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| RuntimeError::io(action, path, error))?;
    if bytes.len() > max_bytes {
        return Err(RuntimeError::InvalidArgument(format!(
            "{} 超过 {} 字节上限",
            path.display(),
            max_bytes
        )));
    }
    Ok(bytes)
}

fn write_note_export(destination: &Path, content: &str) -> Result<PathBuf, RuntimeError> {
    if content.len() > NOTE_EXPORT_MAX_BYTES {
        return Err(RuntimeError::InvalidArgument(format!(
            "导出内容超过 {} MiB 上限",
            NOTE_EXPORT_MAX_BYTES / (1024 * 1024)
        )));
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(destination).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            RuntimeError::InvalidArgument(format!(
                "导出目标已存在，拒绝覆盖: {}",
                destination.display()
            ))
        } else {
            RuntimeError::io("创建笔记导出文件", destination, error)
        }
    })?;
    let result = (|| -> Result<(), RuntimeError> {
        orbit_storage::restrict_private_path(destination, false)
            .map_err(|error| RuntimeError::io("限制笔记导出文件权限", destination, error))?;
        file.write_all(content.as_bytes())
            .map_err(|error| RuntimeError::io("写入笔记导出文件", destination, error))?;
        file.sync_all()
            .map_err(|error| RuntimeError::io("同步笔记导出文件", destination, error))?;
        Ok(())
    })();
    drop(file);
    if let Err(error) = result {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    Ok(destination.to_path_buf())
}

fn resolve_import_folder(
    folders: &[NoteFolder],
    folder_id: Option<&NoteFolderId>,
    folder_path: Option<&str>,
    fallback: Option<&NoteFolderId>,
) -> Option<NoteFolderId> {
    if let Some(folder_id) = folder_id
        && folders.iter().any(|folder| &folder.id == folder_id)
    {
        return Some(folder_id.clone());
    }
    if let Some(folder_path) = folder_path
        && let Some(folder) = folders
            .iter()
            .find(|folder| note_folder_path(folders, &folder.id).as_deref() == Some(folder_path))
    {
        return Some(folder.id.clone());
    }
    fallback
        .filter(|folder_id| folders.iter().any(|folder| &folder.id == *folder_id))
        .cloned()
}

fn validate_draft_id(draft_id: &str) -> Result<(), RuntimeError> {
    let trimmed = draft_id.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 128
        || trimmed
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(RuntimeError::InvalidArgument(
            "笔记草稿标识格式无效".to_owned(),
        ));
    }
    Ok(())
}

fn note_draft_path(directory: &Path, draft_id: &str) -> PathBuf {
    directory.join(format!(
        "{}{NOTE_DRAFT_EXTENSION}",
        encode_hex(draft_id.as_bytes())
    ))
}

fn validate_draft_target(path: &Path) -> Result<(), RuntimeError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(RuntimeError::invalid_path(path, "笔记草稿目标不是普通文件"))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RuntimeError::io("检查笔记草稿目标", path, error)),
    }
}

fn count_draft_files(directory: &Path) -> Result<usize, RuntimeError> {
    let entries = fs::read_dir(directory)
        .map_err(|error| RuntimeError::io("读取笔记草稿目录", directory, error))?;
    let mut count = 0;
    for entry in entries {
        let entry =
            entry.map_err(|error| RuntimeError::io("读取笔记草稿目录", directory, error))?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with(NOTE_DRAFT_EXTENSION))
        {
            count += 1;
        }
    }
    Ok(count)
}

fn write_atomic_private_file(
    directory: &Path,
    destination: &Path,
    bytes: &[u8],
) -> Result<(), RuntimeError> {
    if bytes.len() > usize::try_from(MAX_NOTE_DRAFT_FILE_BYTES).unwrap_or(usize::MAX) {
        return Err(RuntimeError::InvalidArgument(
            "笔记草稿文件超过大小上限".to_owned(),
        ));
    }
    let counter = NOTE_DRAFT_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = directory.join(format!(
        ".draft-{}-{}-{counter}.tmp",
        now_ms(),
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|error| RuntimeError::io("创建笔记草稿临时文件", &temporary, error))?;
    let write_result = (|| -> Result<(), RuntimeError> {
        orbit_storage::restrict_private_path(&temporary, false)
            .map_err(|error| RuntimeError::io("限制笔记草稿权限", &temporary, error))?;
        file.write_all(bytes)
            .map_err(|error| RuntimeError::io("写入笔记草稿", &temporary, error))?;
        file.sync_all()
            .map_err(|error| RuntimeError::io("同步笔记草稿", &temporary, error))?;
        Ok(())
    })();
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    validate_draft_target(destination)?;
    let rename_result = match fs::rename(&temporary, destination) {
        Err(_error) if cfg!(windows) && destination.exists() => fs::remove_file(destination)
            .map_err(|error| RuntimeError::io("替换笔记草稿", destination, error))
            .and_then(|()| {
                fs::rename(&temporary, destination)
                    .map_err(|error| RuntimeError::io("替换笔记草稿", destination, error))
            }),
        result => result.map_err(|error| RuntimeError::io("替换笔记草稿", destination, error)),
    };
    if let Err(error) = rename_result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn note_trash_relative_path(id: &NoteId) -> String {
    format!("{NOTE_TRASH_PREFIX}{}", encode_hex(id.as_str().as_bytes()))
}

pub(crate) fn note_id_from_trash_entry(entry: &TrashEntry) -> Option<NoteId> {
    let encoded = entry.original_path.strip_prefix(NOTE_TRASH_PREFIX)?;
    let bytes = decode_hex(encoded)?;
    let raw = String::from_utf8(bytes).ok()?;
    NoteId::parse(raw).ok()
}

fn trashed_note_ids(repository: &SqliteWorkspace) -> Result<HashSet<String>, RuntimeError> {
    let entries = repository.list_trash(&TrashQuery {
        kinds: vec![TrashKind::Note],
        ..TrashQuery::default()
    })?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| note_id_from_trash_entry(&entry))
        .map(|id| id.as_str().to_owned())
        .collect())
}

fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(DIGITS[usize::from(byte >> 4)] as char);
        encoded.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    encoded
}

fn decode_hex(encoded: &str) -> Option<Vec<u8>> {
    if !encoded.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    for pair in encoded.as_bytes().as_chunks::<2>().0 {
        let high = hex_digit(pair[0])?;
        let low = hex_digit(pair[1])?;
        bytes.push((high << 4) | low);
    }
    Some(bytes)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

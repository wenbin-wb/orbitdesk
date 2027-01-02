use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::OrbitError;
use crate::machine::{MachineId, normalize_tags};
use crate::secret::SecretString;

const MAX_NOTE_ID_CHARS: usize = 128;
const MAX_NOTE_TITLE_CHARS: usize = 200;
const MAX_NOTE_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_NOTE_SUMMARY_CHARS: usize = 240;
const MAX_NOTE_PATH_CHARS: usize = 4096;
const MAX_FOLDER_NAME_CHARS: usize = 80;
const MAX_SEARCH_CHARS: usize = 256;
const MAX_QUERY_LIMIT: u32 = 1_000;
const MAX_NOTE_DRAFT_TITLE_CHARS: usize = 1_024;
const MAX_NOTE_DRAFT_TAG_COUNT: usize = 128;
const MAX_NOTE_DRAFT_TAG_CHARS: usize = 256;
const MAX_NOTE_DRAFT_HOST_CHARS: usize = 512;
const MAX_NOTE_DRAFT_PATH_CHARS: usize = 8_192;

pub const NOTE_EXPORT_MAX_BYTES: usize = 32 * 1024 * 1024;
pub const NOTE_MARKDOWN_IMPORT_MAX_BYTES: usize = 3 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct NoteId(String);

impl NoteId {
    pub fn parse(value: impl Into<String>) -> Result<Self, OrbitError> {
        parse_identifier(value.into(), "笔记标识").map(Self)
    }

    pub fn generate() -> Self {
        Self(format!("note_{}", Uuid::new_v4()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for NoteId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("NoteId").field(&self.0).finish()
    }
}

impl fmt::Display for NoteId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for NoteId {
    type Err = OrbitError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct NoteFolderId(String);

impl NoteFolderId {
    pub fn parse(value: impl Into<String>) -> Result<Self, OrbitError> {
        parse_identifier(value.into(), "笔记文件夹标识").map(Self)
    }

    pub fn generate() -> Self {
        Self(format!("folder_{}", Uuid::new_v4()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for NoteFolderId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("NoteFolderId")
            .field(&self.0)
            .finish()
    }
}

impl fmt::Display for NoteFolderId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for NoteFolderId {
    type Err = OrbitError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

fn parse_identifier(value: String, label: &str) -> Result<String, OrbitError> {
    let trimmed = value.trim();
    let valid = !trimmed.is_empty()
        && trimmed.chars().count() <= MAX_NOTE_ID_CHARS
        && !trimmed.chars().any(|character| {
            character.is_control() || character.is_whitespace() || matches!(character, '/' | '\\')
        });
    if !valid {
        return Err(OrbitError::invalid_argument(format!("{label}格式无效")));
    }
    Ok(trimmed.to_owned())
}

impl TryFrom<&str> for NoteId {
    type Error = OrbitError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteFolder {
    pub id: NoteFolderId,
    pub name: String,
    pub parent_id: Option<NoteFolderId>,
    pub position: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl NoteFolder {
    pub fn create(
        id: NoteFolderId,
        name: impl AsRef<str>,
        parent_id: Option<NoteFolderId>,
        position: i64,
        now: i64,
    ) -> Result<Self, OrbitError> {
        let name = normalize_folder_name(name.as_ref())?;
        Ok(Self {
            id,
            name,
            parent_id,
            position,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn apply_update(
        &mut self,
        name: Option<&str>,
        parent_id: Option<Option<NoteFolderId>>,
        position: Option<i64>,
        now: i64,
    ) -> Result<(), OrbitError> {
        if let Some(name) = name {
            self.name = normalize_folder_name(name)?;
        }
        if let Some(parent_id) = parent_id {
            if parent_id.as_ref() == Some(&self.id) {
                return Err(OrbitError::invalid_argument("文件夹不能成为自己的父文件夹"));
            }
            self.parent_id = parent_id;
        }
        if let Some(position) = position {
            self.position = position;
        }
        self.updated_at = now;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoteFolderDeleteSummary {
    pub deleted_folders: usize,
    pub unfiled_notes: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NoteSort {
    #[default]
    Recent,
    Favorite,
    Updated,
    Created,
    Title,
}

impl NoteSort {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::Favorite => "favorite",
            Self::Updated => "updated",
            Self::Created => "created",
            Self::Title => "title",
        }
    }

    pub fn parse(value: &str) -> Result<Self, OrbitError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "recent" => Ok(Self::Recent),
            "favorite" | "favorite_first" => Ok(Self::Favorite),
            "updated" => Ok(Self::Updated),
            "created" => Ok(Self::Created),
            "title" | "name" => Ok(Self::Title),
            _ => Err(OrbitError::invalid_argument("不支持的笔记排序方式")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteQuery {
    pub folder_id: Option<NoteFolderId>,
    pub host_id: Option<String>,
    pub tag: Option<String>,
    pub search: Option<String>,
    pub favorites_only: bool,
    pub pinned_first: bool,
    pub sort: NoteSort,
    pub limit: Option<u32>,
    pub offset: u32,
}

impl Default for NoteQuery {
    fn default() -> Self {
        Self {
            folder_id: None,
            host_id: None,
            tag: None,
            search: None,
            favorites_only: false,
            pinned_first: true,
            sort: NoteSort::Recent,
            limit: None,
            offset: 0,
        }
    }
}

impl NoteQuery {
    pub fn validate(&self) -> Result<(), OrbitError> {
        if let Some(host_id) = &self.host_id
            && !host_id.trim().is_empty()
        {
            MachineId::parse(host_id)?;
        }
        if let Some(tag) = &self.tag {
            let normalized = normalize_tags([tag])?;
            if normalized.len() != 1 {
                return Err(OrbitError::invalid_argument("标签筛选不能为空"));
            }
        }
        if let Some(search) = &self.search
            && (search.chars().count() > MAX_SEARCH_CHARS || search.contains('\0'))
        {
            return Err(OrbitError::invalid_argument("笔记搜索词格式无效"));
        }
        if self.limit.is_some_and(|limit| limit > MAX_QUERY_LIMIT) {
            return Err(OrbitError::invalid_argument(format!(
                "单次最多查询 {MAX_QUERY_LIMIT} 条笔记"
            )));
        }
        Ok(())
    }

    pub fn normalized_tag(&self) -> Result<Option<String>, OrbitError> {
        self.validate()?;
        self.tag
            .as_deref()
            .map(|tag| normalize_tags([tag]).map(|mut tags| tags.remove(0).to_lowercase()))
            .transpose()
    }

    pub fn normalized_host_id(&self) -> Result<Option<String>, OrbitError> {
        self.validate()?;
        self.host_id
            .as_deref()
            .map(|host_id| {
                if host_id.trim().is_empty() {
                    Ok(String::new())
                } else {
                    Ok(MachineId::parse(host_id)?.as_str().to_owned())
                }
            })
            .transpose()
    }

    pub fn normalized_search(&self) -> Option<String> {
        self.search
            .as_deref()
            .map(str::trim)
            .filter(|search| !search.is_empty())
            .map(str::to_owned)
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct NoteInput {
    pub title: String,
    pub body: SecretString,
    pub folder_id: Option<NoteFolderId>,
    pub host_id: String,
    pub local_path: String,
    pub tags: Vec<String>,
    pub is_pinned: bool,
    pub is_favorite: bool,
    pub position: i64,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct NoteUpdate {
    pub title: Option<String>,
    pub body: Option<SecretString>,
    pub folder_id: Option<Option<NoteFolderId>>,
    pub host_id: Option<String>,
    pub local_path: Option<String>,
    pub tags: Option<Vec<String>>,
    pub is_pinned: Option<bool>,
    pub is_favorite: Option<bool>,
    pub position: Option<i64>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteDraft {
    pub draft_id: String,
    pub note_id: Option<String>,
    pub title: String,
    pub body: SecretString,
    pub folder_id: Option<String>,
    pub host_id: String,
    pub local_path: String,
    pub tags: Vec<String>,
    pub updated_at: i64,
}

impl fmt::Debug for NoteDraft {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NoteDraft")
            .field("draft_id", &self.draft_id)
            .field("note_id", &self.note_id)
            .field("title", &self.title)
            .field("body", &"[REDACTED]")
            .field("folder_id", &self.folder_id)
            .field("host_id", &self.host_id)
            .field("local_path", &self.local_path)
            .field("tags", &self.tags)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

impl NoteDraft {
    pub fn validate(&self) -> Result<(), OrbitError> {
        let normalized_draft_id = parse_identifier(self.draft_id.clone(), "笔记草稿标识")?;
        if normalized_draft_id != self.draft_id {
            return Err(OrbitError::invalid_argument("笔记草稿标识格式无效"));
        }
        if let Some(note_id) = &self.note_id {
            NoteId::parse(note_id.clone())?;
        }
        if let Some(folder_id) = &self.folder_id {
            NoteFolderId::parse(folder_id.clone())?;
        }
        if self.title.chars().count() > MAX_NOTE_DRAFT_TITLE_CHARS || self.title.contains('\0') {
            return Err(OrbitError::invalid_argument("笔记草稿标题格式无效"));
        }
        validate_note_body(self.body.expose())?;
        if self.host_id.chars().count() > MAX_NOTE_DRAFT_HOST_CHARS || self.host_id.contains('\0') {
            return Err(OrbitError::invalid_argument("笔记草稿主机绑定格式无效"));
        }
        if self.local_path.chars().count() > MAX_NOTE_DRAFT_PATH_CHARS
            || self.local_path.contains('\0')
        {
            return Err(OrbitError::invalid_argument("笔记草稿路径绑定格式无效"));
        }
        if self.tags.len() > MAX_NOTE_DRAFT_TAG_COUNT
            || self
                .tags
                .iter()
                .any(|tag| tag.chars().count() > MAX_NOTE_DRAFT_TAG_CHARS || tag.contains('\0'))
        {
            return Err(OrbitError::invalid_argument("笔记草稿标签格式无效"));
        }
        if self.updated_at < 0 {
            return Err(OrbitError::invalid_argument("笔记草稿时间必须为非负数"));
        }
        Ok(())
    }

    pub fn is_blank_new(&self) -> bool {
        self.note_id.is_none()
            && self.title.trim().is_empty()
            && self.body.expose().trim().is_empty()
            && self.host_id.trim().is_empty()
            && self.local_path.trim().is_empty()
            && self.tags.iter().all(|tag| tag.trim().is_empty())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct MarkdownNoteImport {
    pub input: NoteInput,
    pub folder_id: Option<NoteFolderId>,
    pub folder_path: Option<String>,
}

impl fmt::Debug for MarkdownNoteImport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MarkdownNoteImport")
            .field("title", &self.input.title)
            .field("body", &"[REDACTED]")
            .field("folder_id", &self.folder_id)
            .field("folder_path", &self.folder_path)
            .finish()
    }
}

#[derive(Serialize)]
pub struct NotesExportDocument {
    pub format: &'static str,
    pub version: u32,
    pub exported_at_ms: i64,
    pub secrets_included: bool,
    pub security_notice: &'static str,
    pub folders: Vec<NotesExportFolder>,
    pub notes: Vec<NotesExportNote>,
}

#[derive(Serialize)]
pub struct NotesExportFolder {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub path: String,
    pub position: i64,
}

#[derive(Serialize)]
pub struct NotesExportNote {
    pub id: String,
    pub title: String,
    pub body: SecretString,
    pub folder_id: Option<String>,
    pub folder_path: Option<String>,
    pub host_id: String,
    pub local_path: String,
    pub tags: Vec<String>,
    pub is_pinned: bool,
    pub is_favorite: bool,
    pub position: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_viewed_at: Option<i64>,
}

impl fmt::Debug for NotesExportNote {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NotesExportNote")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("body", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Note {
    pub id: NoteId,
    pub title: String,
    pub summary: String,
    pub body: SecretString,
    pub folder_id: Option<NoteFolderId>,
    pub host_id: String,
    pub local_path: String,
    pub tags: Vec<String>,
    pub is_pinned: bool,
    pub is_favorite: bool,
    pub position: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_viewed_at: Option<i64>,
}

impl fmt::Debug for Note {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Note")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("summary", &"[REDACTED]")
            .field("body", &"[REDACTED]")
            .field("folder_id", &self.folder_id)
            .field("host_id", &self.host_id)
            .field("local_path", &self.local_path)
            .field("tags", &self.tags)
            .field("is_pinned", &self.is_pinned)
            .field("is_favorite", &self.is_favorite)
            .field("position", &self.position)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .field("last_viewed_at", &self.last_viewed_at)
            .finish()
    }
}

impl Note {
    pub fn create(id: NoteId, input: NoteInput, now: i64) -> Result<Self, OrbitError> {
        validate_note_body(input.body.expose())?;
        let host_id = normalize_host_reference(&input.host_id)?;
        let local_path = normalize_local_path_reference(&input.local_path)?;
        let tags = normalize_tags(&input.tags)?;
        let title = normalize_note_title(&input.title, input.body.expose())?;
        let summary = markdown_summary(input.body.expose(), MAX_NOTE_SUMMARY_CHARS);
        Ok(Self {
            id,
            title,
            summary,
            body: input.body,
            folder_id: input.folder_id,
            host_id,
            local_path,
            tags,
            is_pinned: input.is_pinned,
            is_favorite: input.is_favorite,
            position: input.position,
            created_at: now,
            updated_at: now,
            last_viewed_at: None,
        })
    }

    pub fn apply_update(&mut self, update: NoteUpdate, now: i64) -> Result<(), OrbitError> {
        let body_changed = update.body.is_some();
        if let Some(body) = update.body {
            validate_note_body(body.expose())?;
            self.body = body;
        }
        if let Some(title) = update.title {
            self.title = normalize_note_title(&title, self.body.expose())?;
        }
        if body_changed {
            self.summary = markdown_summary(self.body.expose(), MAX_NOTE_SUMMARY_CHARS);
        }
        if let Some(folder_id) = update.folder_id {
            self.folder_id = folder_id;
        }
        if let Some(host_id) = update.host_id {
            self.host_id = normalize_host_reference(&host_id)?;
        }
        if let Some(local_path) = update.local_path {
            self.local_path = normalize_local_path_reference(&local_path)?;
        }
        if let Some(tags) = update.tags {
            self.tags = normalize_tags(tags)?;
        }
        if let Some(is_pinned) = update.is_pinned {
            self.is_pinned = is_pinned;
        }
        if let Some(is_favorite) = update.is_favorite {
            self.is_favorite = is_favorite;
        }
        if let Some(position) = update.position {
            self.position = position;
        }
        self.updated_at = now;
        Ok(())
    }

    pub fn mark_viewed(&mut self, now: i64) -> Result<(), OrbitError> {
        if now <= 0 {
            return Err(OrbitError::invalid_argument("浏览时间必须为正数"));
        }
        self.last_viewed_at = Some(now);
        Ok(())
    }

    pub fn matches_search(&self, query: &str) -> bool {
        let terms = query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        if terms.is_empty() {
            return true;
        }
        let metadata = format!(
            "{}\n{}\n{}\n{}\n{}",
            self.title,
            self.summary,
            self.tags.join("\n"),
            self.host_id,
            self.local_path
        )
        .to_lowercase();
        let body = self.body.expose().to_lowercase();
        terms
            .iter()
            .all(|term| metadata.contains(term) || body.contains(term))
    }
}

pub fn note_folder_path(folders: &[NoteFolder], id: &NoteFolderId) -> Option<String> {
    let mut names = Vec::new();
    let mut current = Some(id);
    while let Some(folder_id) = current {
        if names.len() > folders.len() {
            return None;
        }
        let folder = folders.iter().find(|folder| &folder.id == folder_id)?;
        names.push(folder.name.clone());
        current = folder.parent_id.as_ref();
    }
    names.reverse();
    Some(names.join(" / "))
}

pub fn export_note_markdown(note: &Note, folder_path: Option<&str>) -> String {
    markdown_note_document(note, folder_path, true)
}

pub fn export_notes_markdown(
    notes: &[Note],
    folders: &[NoteFolder],
    exported_at_ms: i64,
) -> String {
    let mut output = format!(
        "<!-- OrbitDesk Notes 导出；仅包含笔记元数据与正文，不包含密码、密钥、令牌或其他凭据。 -->\n# OrbitDesk Notes 导出\n\n- 导出时间（Unix ms）：{exported_at_ms}\n- 笔记数量：{}\n",
        notes.len()
    );
    for (index, note) in notes.iter().enumerate() {
        let folder_path = note
            .folder_id
            .as_ref()
            .and_then(|folder_id| note_folder_path(folders, folder_id));
        output.push_str(&format!(
            "\n---\n\n<!-- orbitdesk-note-export:start {} -->\n",
            index + 1
        ));
        output.push_str(&markdown_note_document(note, folder_path.as_deref(), false));
        output.push_str("\n<!-- orbitdesk-note-export:end -->\n");
    }
    output
}

pub fn export_notes_json(
    notes: &[Note],
    folders: &[NoteFolder],
    exported_at_ms: i64,
) -> Result<String, OrbitError> {
    let exported_folders = folders
        .iter()
        .map(|folder| NotesExportFolder {
            id: folder.id.as_str().to_owned(),
            name: folder.name.clone(),
            parent_id: folder.parent_id.as_ref().map(|id| id.as_str().to_owned()),
            path: note_folder_path(folders, &folder.id).unwrap_or_else(|| folder.name.clone()),
            position: folder.position,
        })
        .collect::<Vec<_>>();
    let exported_notes = notes
        .iter()
        .map(|note| NotesExportNote {
            id: note.id.as_str().to_owned(),
            title: note.title.clone(),
            body: note.body.clone(),
            folder_id: note.folder_id.as_ref().map(|id| id.as_str().to_owned()),
            folder_path: note
                .folder_id
                .as_ref()
                .and_then(|id| note_folder_path(folders, id)),
            host_id: note.host_id.clone(),
            local_path: note.local_path.clone(),
            tags: note.tags.clone(),
            is_pinned: note.is_pinned,
            is_favorite: note.is_favorite,
            position: note.position,
            created_at: note.created_at,
            updated_at: note.updated_at,
            last_viewed_at: note.last_viewed_at,
        })
        .collect::<Vec<_>>();
    let document = NotesExportDocument {
        format: "orbitdesk.notes.export",
        version: 1,
        exported_at_ms,
        secrets_included: false,
        security_notice: "仅包含笔记元数据与正文，不包含密码、密钥、令牌或其他凭据。",
        folders: exported_folders,
        notes: exported_notes,
    };
    serde_json::to_string_pretty(&document)
        .map_err(|error| OrbitError::internal(format!("序列化笔记导出失败: {error}")))
}

pub fn parse_markdown_import(source: &str) -> Result<MarkdownNoteImport, OrbitError> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    if source.trim().is_empty() {
        return Err(OrbitError::invalid_argument("导入的 Markdown 内容为空"));
    }
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let (front_matter, body) = split_note_front_matter(&normalized)?;
    let mut input = NoteInput::default();
    let mut folder_id = None;
    let mut folder_path = None;
    if let Some(front_matter) = front_matter {
        for line in front_matter.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "title" => input.title = parse_front_matter_text(value, "标题")?,
                "tags" => input.tags = parse_front_matter_tags(value)?,
                "folder_id" if !value.is_empty() => {
                    folder_id = Some(NoteFolderId::parse(parse_front_matter_text(
                        value,
                        "文件夹标识",
                    )?)?);
                }
                "folder" if !value.is_empty() => {
                    folder_path = Some(parse_front_matter_text(value, "文件夹路径")?);
                }
                "host_id" => input.host_id = parse_front_matter_text(value, "主机绑定")?,
                "local_path" => input.local_path = parse_front_matter_text(value, "路径绑定")?,
                _ => {}
            }
        }
    }
    if body.trim().is_empty() {
        return Err(OrbitError::invalid_argument("导入的 Markdown 正文为空"));
    }
    validate_note_body(&body)?;
    input.body = SecretString::from(body);
    Ok(MarkdownNoteImport {
        input,
        folder_id,
        folder_path,
    })
}

pub fn markdown_title(body: &str) -> Option<String> {
    let mut in_fence = false;
    let mut fallback = None;
    for line in body.lines() {
        let trimmed = line.trim();
        if is_markdown_fence(trimmed) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() {
            continue;
        }
        let content = strip_block_prefix(trimmed);
        if let Some(heading) = markdown_heading(content) {
            return Some(heading);
        }
        if fallback.is_none() && !is_markdown_separator(content) {
            let text = markdown_inline_text(content);
            let text = collapse_whitespace(&text);
            if !text.is_empty() {
                fallback = Some(text);
            }
        }
    }
    fallback
}

pub fn markdown_summary(body: &str, max_chars: usize) -> String {
    let mut in_fence = false;
    let mut parts = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if is_markdown_fence(trimmed) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || is_markdown_separator(trimmed) {
            continue;
        }
        let content = strip_block_prefix(trimmed);
        if markdown_heading(content).is_some() {
            parts.push(markdown_inline_text(strip_heading_marker(content)));
        } else {
            parts.push(markdown_inline_text(content));
        }
    }
    let text = collapse_whitespace(&parts.join(" "));
    truncate_chars(&text, max_chars)
}

fn normalize_note_title(explicit: &str, body: &str) -> Result<String, OrbitError> {
    let title = if explicit.trim().is_empty() {
        markdown_title(body).unwrap_or_else(|| "未命名笔记".to_owned())
    } else {
        let title = explicit.trim();
        if title.chars().any(|character| character.is_control()) {
            return Err(OrbitError::invalid_argument("笔记标题不能包含控制字符"));
        }
        if title.chars().count() > MAX_NOTE_TITLE_CHARS {
            return Err(OrbitError::invalid_argument(format!(
                "笔记标题不能超过 {MAX_NOTE_TITLE_CHARS} 个字符"
            )));
        }
        title.to_owned()
    };
    Ok(truncate_chars(&title, MAX_NOTE_TITLE_CHARS))
}

fn validate_note_body(body: &str) -> Result<(), OrbitError> {
    if body.len() > MAX_NOTE_BODY_BYTES {
        return Err(OrbitError::invalid_argument(format!(
            "笔记正文不能超过 {} MiB",
            MAX_NOTE_BODY_BYTES / (1024 * 1024)
        )));
    }
    if body.contains('\0') {
        return Err(OrbitError::invalid_argument("笔记正文不能包含 NUL 字符"));
    }
    Ok(())
}

fn markdown_note_document(note: &Note, folder_path: Option<&str>, include_notice: bool) -> String {
    let mut output = String::new();
    output.push_str("---\n");
    output.push_str(&format!(
        "title: {}\n",
        serde_json::to_string(&note.title).unwrap_or_else(|_| "\"未命名笔记\"".to_owned())
    ));
    output.push_str(&format!(
        "tags: {}\n",
        serde_json::to_string(&note.tags).unwrap_or_else(|_| "[]".to_owned())
    ));
    if let Some(folder_id) = &note.folder_id {
        output.push_str(&format!(
            "folder_id: {}\n",
            serde_json::to_string(folder_id.as_str()).unwrap_or_else(|_| "\"\"".to_owned())
        ));
    }
    if let Some(folder_path) = folder_path {
        output.push_str(&format!(
            "folder: {}\n",
            serde_json::to_string(folder_path).unwrap_or_else(|_| "\"\"".to_owned())
        ));
    }
    output.push_str(&format!(
        "host_id: {}\n",
        serde_json::to_string(&note.host_id).unwrap_or_else(|_| "\"\"".to_owned())
    ));
    output.push_str(&format!(
        "local_path: {}\n",
        serde_json::to_string(&note.local_path).unwrap_or_else(|_| "\"\"".to_owned())
    ));
    if include_notice {
        output.push_str(
            "# OrbitDesk Notes 导出；仅包含笔记元数据与正文，不包含密码、密钥、令牌或其他凭据。\n",
        );
    }
    output.push_str("---\n\n");
    output.push_str(note.body.expose());
    output
}

fn split_note_front_matter(source: &str) -> Result<(Option<&str>, String), OrbitError> {
    let Some(rest) = source.strip_prefix("---\n") else {
        return Ok((None, source.to_owned()));
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches('\n').trim_end_matches(' ');
        if trimmed == "---" {
            let front_matter = &rest[..offset];
            let mut body = rest[offset + line.len()..].to_owned();
            if body.starts_with('\n') {
                body.remove(0);
            }
            return Ok((Some(front_matter), body));
        }
        offset += line.len();
    }
    Err(OrbitError::invalid_argument(
        "Markdown 元数据块缺少结束分隔符",
    ))
}

fn parse_front_matter_text(value: &str, label: &str) -> Result<String, OrbitError> {
    let value = value.trim();
    if value.starts_with('"') {
        return serde_json::from_str::<String>(value)
            .map_err(|_| OrbitError::invalid_argument(format!("Markdown {label}格式无效")));
    }
    if value.contains('\0') {
        return Err(OrbitError::invalid_argument(format!(
            "Markdown {label}格式无效"
        )));
    }
    Ok(value.to_owned())
}

fn parse_front_matter_tags(value: &str) -> Result<Vec<String>, OrbitError> {
    let value = value.trim();
    if value.is_empty() || value == "[]" {
        return Ok(Vec::new());
    }
    let tags = if value.starts_with('[') {
        serde_json::from_str::<Vec<String>>(value)
            .map_err(|_| OrbitError::invalid_argument("Markdown 标签格式无效"))?
    } else {
        value
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect()
    };
    normalize_tags(tags)
}

fn normalize_folder_name(value: &str) -> Result<String, OrbitError> {
    let name = value.trim();
    if name.is_empty()
        || name.chars().count() > MAX_FOLDER_NAME_CHARS
        || name.chars().any(char::is_control)
        || name.contains('/')
        || name.contains('\\')
        || matches!(name, "." | "..")
    {
        return Err(OrbitError::invalid_argument("笔记文件夹名称格式无效"));
    }
    Ok(name.to_owned())
}

fn normalize_host_reference(value: &str) -> Result<String, OrbitError> {
    let value = value.trim();
    if value.is_empty() {
        Ok(String::new())
    } else {
        MachineId::parse(value).map(|id| id.as_str().to_owned())
    }
}

fn normalize_local_path_reference(value: &str) -> Result<String, OrbitError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    if value.chars().count() > MAX_NOTE_PATH_CHARS
        || value.chars().any(|character| character.is_control())
    {
        return Err(OrbitError::invalid_argument("笔记本地路径格式无效"));
    }
    for component in value.split(['/', '\\']) {
        if component == ".." {
            return Err(OrbitError::invalid_argument(
                "笔记本地路径不能包含上级目录片段",
            ));
        }
    }
    Ok(value.to_owned())
}

fn is_markdown_fence(line: &str) -> bool {
    line.starts_with("```") || line.starts_with("~~~")
}

fn markdown_heading(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|byte| *byte == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed.get(hashes..)?.trim_start();
    if rest.len() == trimmed.get(hashes..)?.len() {
        return None;
    }
    let text = rest.trim_end_matches('#').trim();
    let text = markdown_inline_text(text);
    let text = collapse_whitespace(&text);
    (!text.is_empty()).then_some(text)
}

fn strip_heading_marker(line: &str) -> &str {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|byte| *byte == b'#').count();
    trimmed.get(hashes..).unwrap_or(trimmed).trim()
}

fn strip_block_prefix(line: &str) -> &str {
    let mut current = line.trim_start();
    loop {
        let next = current
            .strip_prefix('>')
            .map(str::trim_start)
            .unwrap_or(current);
        if next == current {
            break;
        }
        current = next;
    }
    let bytes = current.as_bytes();
    let marker_len = if matches!(bytes.first(), Some(b'-' | b'*' | b'+')) {
        if matches!(bytes.get(1), Some(b' ' | b'\t')) {
            2
        } else {
            0
        }
    } else {
        let digits = bytes
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits > 0
            && matches!(bytes.get(digits), Some(b'.' | b')'))
            && matches!(bytes.get(digits + 1), Some(b' ' | b'\t'))
        {
            digits + 2
        } else {
            0
        }
    };
    let current = current.get(marker_len..).unwrap_or(current).trim_start();
    current
        .strip_prefix("[ ] ")
        .or_else(|| current.strip_prefix("[x] "))
        .or_else(|| current.strip_prefix("[X] "))
        .unwrap_or(current)
        .trim_start()
}

fn is_markdown_separator(line: &str) -> bool {
    let compact = line.chars().filter(|character| !character.is_whitespace());
    let chars = compact.collect::<Vec<_>>();
    !chars.is_empty()
        && chars
            .iter()
            .all(|character| matches!(character, '-' | '|' | ':' | '=' | '_' | '*'))
        && chars
            .iter()
            .any(|character| matches!(character, '-' | '=' | '_'))
}

fn markdown_inline_text(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let characters = value.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '!'
            && characters.get(index + 1) == Some(&'[')
            && let Some((text, consumed)) = parse_markdown_link(&characters[index + 1..])
        {
            output.push_str(&text);
            index += consumed + 1;
            continue;
        }
        if characters[index] == '['
            && let Some((text, consumed)) = parse_markdown_link(&characters[index..])
        {
            output.push_str(&text);
            index += consumed;
            continue;
        }
        if characters[index] == '<'
            && let Some(relative_end) = characters[index + 1..]
                .iter()
                .position(|character| *character == '>')
        {
            let end = index + 1 + relative_end;
            let candidate = characters[index + 1..end].iter().collect::<String>();
            if candidate.starts_with('/') || candidate.contains(' ') || candidate.contains('=') {
                index = end + 1;
                continue;
            }
        }
        if characters[index] == '_' {
            let inside_word = index
                .checked_sub(1)
                .and_then(|previous| characters.get(previous))
                .is_some_and(|character| character.is_alphanumeric())
                && characters
                    .get(index + 1)
                    .is_some_and(|character| character.is_alphanumeric());
            if inside_word {
                output.push('_');
            }
            index += 1;
            continue;
        }
        if characters[index] == '~' {
            if characters.get(index + 1) == Some(&'~') {
                index += 2;
            } else {
                output.push('~');
                index += 1;
            }
            continue;
        }
        if matches!(characters[index], '`' | '*') {
            index += 1;
            continue;
        }
        if characters[index] == '|' {
            output.push(' ');
        } else {
            output.push(characters[index]);
        }
        index += 1;
    }
    output
}

fn parse_markdown_link(characters: &[char]) -> Option<(String, usize)> {
    if characters.first() != Some(&'[') {
        return None;
    }
    let label_end = characters
        .iter()
        .enumerate()
        .skip(1)
        .find_map(|(index, character)| (*character == ']').then_some(index))?;
    if characters.get(label_end + 1) != Some(&'(') {
        return None;
    }
    let destination_end = characters
        .iter()
        .enumerate()
        .skip(label_end + 2)
        .find_map(|(index, character)| (*character == ')').then_some(index))?;
    let label = characters[1..label_end].iter().collect::<String>();
    Some((label, destination_end + 1))
}

fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_owned();
    }
    if max_chars == 0 {
        return String::new();
    }
    let mut output = value
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect::<String>();
    output.push('…');
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> NoteInput {
        NoteInput {
            body: SecretString::from(
                "```sh\necho hidden\n```\n# 排障记录\n\n检查 **网络** 与 [文档](https://example.com)。\n",
            ),
            tags: vec!["ops".to_owned(), "OPS".to_owned()],
            host_id: "edge-01".to_owned(),
            local_path: "~/notes/runbook.md".to_owned(),
            ..NoteInput::default()
        }
    }

    #[test]
    fn markdown_title_summary_and_search_work() {
        assert_eq!(
            markdown_title("```md\n# ignored\n```\n## 真正标题\n正文"),
            Some("真正标题".to_owned())
        );
        assert_eq!(
            markdown_title("- **第一项** 内容"),
            Some("第一项 内容".to_owned())
        );
        assert_eq!(
            markdown_summary(
                "> ## 标题\n\n检查 **网络** 与 [文档](https://example.com)。",
                50
            ),
            "标题 检查 网络 与 文档。"
        );
        assert_eq!(
            markdown_summary("路径 ~/notes 与 ~~旧内容~~", 50),
            "路径 ~/notes 与 旧内容"
        );
        let note = Note::create(NoteId::parse("note-a").expect("id"), input(), 10).expect("note");
        assert_eq!(note.title, "排障记录");
        assert!(note.summary.contains("检查 网络 与 文档"));
        assert!(!note.summary.contains("hidden"));
        assert_eq!(note.tags, vec!["ops".to_owned()]);
        assert!(note.matches_search("网络 文档"));
        assert!(note.matches_search("edge-01 ops"));
        assert!(!note.matches_search("不存在"));
    }

    #[test]
    fn note_debug_and_validation_never_expose_body() {
        let note = Note::create(
            NoteId::parse("note-a").expect("id"),
            NoteInput {
                body: SecretString::from("# secret body\nprivate-token-123"),
                ..NoteInput::default()
            },
            1,
        )
        .expect("note");
        let debug = format!("{note:?}");
        assert!(!debug.contains("private-token-123"));
        assert!(debug.contains("[REDACTED]"));

        for path in ["../secret", "~/../../secret"] {
            let error = Note::create(
                NoteId::parse("note-a").expect("id"),
                NoteInput {
                    local_path: path.to_owned(),
                    ..NoteInput::default()
                },
                1,
            )
            .expect_err("path")
            .to_string();
            assert!(!error.contains("secret"));
        }
        assert!(
            Note::create(
                NoteId::parse("note-a").expect("id"),
                NoteInput {
                    host_id: "bad host".to_owned(),
                    ..NoteInput::default()
                },
                1
            )
            .is_err()
        );
    }

    #[test]
    fn note_update_and_view_metadata_are_tracked() {
        let mut note =
            Note::create(NoteId::parse("note-a").expect("id"), input(), 10).expect("note");
        note.apply_update(
            NoteUpdate {
                title: Some("新标题".to_owned()),
                body: Some(SecretString::from("更新后的正文\n\n第二段")),
                tags: Some(vec!["updated".to_owned()]),
                is_favorite: Some(true),
                is_pinned: Some(true),
                folder_id: Some(Some(NoteFolderId::parse("folder-a").expect("folder"))),
                ..NoteUpdate::default()
            },
            20,
        )
        .expect("update");
        assert_eq!(note.title, "新标题");
        assert_eq!(note.summary, "更新后的正文 第二段");
        assert!(note.is_favorite);
        assert!(note.is_pinned);
        assert_eq!(note.updated_at, 20);
        note.mark_viewed(30).expect("viewed");
        assert_eq!(note.last_viewed_at, Some(30));
    }

    #[test]
    fn folders_and_queries_are_validated() {
        let mut folder = NoteFolder::create(
            NoteFolderId::parse("folder-a").expect("id"),
            " Runbooks ",
            None,
            1,
            10,
        )
        .expect("folder");
        assert_eq!(folder.name, "Runbooks");
        assert!(
            folder
                .apply_update(None, Some(Some(folder.id.clone())), None, 11)
                .is_err()
        );
        assert!(
            NoteFolder::create(
                NoteFolderId::parse("folder-b").expect("id"),
                "../escape",
                None,
                0,
                1
            )
            .is_err()
        );
        let mut query = NoteQuery {
            tag: Some(" Ops ".to_owned()),
            host_id: Some("edge-01".to_owned()),
            ..NoteQuery::default()
        };
        assert_eq!(query.normalized_tag().expect("tag").as_deref(), Some("ops"));
        assert_eq!(
            query.normalized_host_id().expect("host").as_deref(),
            Some("edge-01")
        );
        query.limit = Some(MAX_QUERY_LIMIT + 1);
        assert!(query.validate().is_err());
    }

    #[test]
    fn drafts_validate_for_encrypted_storage_without_leaking_debug_body() {
        let draft = NoteDraft {
            draft_id: "draft-note-a".to_owned(),
            note_id: Some("note-a".to_owned()),
            title: "半成品".to_owned(),
            body: SecretString::from("DRAFT_SECRET_BODY_44"),
            folder_id: Some("folder-a".to_owned()),
            host_id: "edge-01".to_owned(),
            local_path: "~/notes/draft.md".to_owned(),
            tags: vec!["ops".to_owned()],
            updated_at: 42,
        };
        draft.validate().expect("valid draft");
        assert!(!draft.is_blank_new());
        let debug = format!("{draft:?}");
        assert!(!debug.contains("DRAFT_SECRET_BODY_44"));
        assert!(debug.contains("[REDACTED]"));

        let mut invalid = draft.clone();
        invalid.draft_id = "../escape".to_owned();
        assert!(invalid.validate().is_err());
        invalid = draft.clone();
        invalid.body = SecretString::from("bad\0body");
        assert!(invalid.validate().is_err());
        invalid = draft;
        invalid.updated_at = -1;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn markdown_and_json_exports_roundtrip_metadata_without_credentials() {
        let folders = vec![
            NoteFolder::create(
                NoteFolderId::parse("folder-root").expect("id"),
                "Runbooks",
                None,
                0,
                1,
            )
            .expect("folder"),
            NoteFolder::create(
                NoteFolderId::parse("folder-child").expect("id"),
                "Linux",
                Some(NoteFolderId::parse("folder-root").expect("id")),
                0,
                1,
            )
            .expect("folder"),
        ];
        let note = Note::create(
            NoteId::parse("note-a").expect("id"),
            NoteInput {
                title: "排障手册".to_owned(),
                body: SecretString::from("# 排障手册\n\n检查 `uptime` 与磁盘。"),
                folder_id: Some(NoteFolderId::parse("folder-child").expect("id")),
                host_id: "edge-01".to_owned(),
                local_path: "~/notes/runbook.md".to_owned(),
                tags: vec!["prod".to_owned(), "ops".to_owned()],
                ..NoteInput::default()
            },
            10,
        )
        .expect("note");
        assert_eq!(
            note_folder_path(&folders, note.folder_id.as_ref().expect("folder")),
            Some("Runbooks / Linux".to_owned())
        );

        let markdown = export_note_markdown(&note, Some("Runbooks / Linux"));
        assert!(markdown.contains("title: \"排障手册\""));
        assert!(markdown.contains("folder: \"Runbooks / Linux\""));
        assert!(markdown.contains("host_id: \"edge-01\""));
        assert!(markdown.contains("不包含密码、密钥、令牌"));
        let imported = parse_markdown_import(&markdown).expect("import exported markdown");
        assert_eq!(imported.input.title, "排障手册");
        assert_eq!(imported.input.body.expose(), note.body.expose());
        assert_eq!(imported.input.tags, vec!["prod", "ops"]);
        assert_eq!(imported.input.host_id, "edge-01");
        assert_eq!(imported.input.local_path, "~/notes/runbook.md");
        assert_eq!(
            imported.folder_id.as_ref().map(NoteFolderId::as_str),
            Some("folder-child")
        );
        assert_eq!(imported.folder_path.as_deref(), Some("Runbooks / Linux"));

        let bundle = export_notes_markdown(std::slice::from_ref(&note), &folders, 50);
        assert!(bundle.contains("笔记数量：1"));
        assert!(bundle.contains("orbitdesk-note-export:end"));

        let json = export_notes_json(std::slice::from_ref(&note), &folders, 50).expect("json");
        assert!(json.contains("\"secrets_included\": false"));
        assert!(json.contains("\"folder_path\": \"Runbooks / Linux\""));
        assert!(json.contains("\"host_id\": \"edge-01\""));
        assert!(!json.contains("\"password\""));
        assert!(!json.contains("\"private_key\""));
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(parsed["notes"][0]["title"], "排障手册");
    }

    #[test]
    fn markdown_import_accepts_plain_text_and_rejects_invalid_blocks() {
        let imported =
            parse_markdown_import("\u{feff}# 普通标题\r\n\r\n正文与 [链接](https://example.com)。")
                .expect("plain markdown");
        assert!(imported.input.title.is_empty());
        assert!(imported.folder_id.is_none());
        assert!(
            imported
                .input
                .body
                .expose()
                .starts_with("# 普通标题\n\n正文")
        );
        let note = Note::create(NoteId::parse("note-import").expect("id"), imported.input, 1)
            .expect("note");
        assert_eq!(note.title, "普通标题");

        assert!(
            parse_markdown_import("---\ntitle: \"缺少结束\"\n正文")
                .expect_err("unterminated metadata")
                .message
                .contains("结束分隔符")
        );
        assert!(
            parse_markdown_import("---\ntitle: \"空正文\"\n---\n\n")
                .expect_err("empty body")
                .message
                .contains("正文为空")
        );
        assert!(
            parse_markdown_import("---\ntags: [\"bad|tag\"]\n---\n正文")
                .expect_err("invalid tag")
                .message
                .contains("标签")
        );
    }
}

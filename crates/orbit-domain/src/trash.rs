use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::OrbitError;
use crate::machine::{MachineId, normalize_tags};

const MAX_TRASH_ID_CHARS: usize = 128;
const MAX_ORIGINAL_PATH_CHARS: usize = 4096;
const MAX_STORED_PATH_CHARS: usize = 4096;
const MAX_REMARK_CHARS: usize = 1024;
const MAX_SEARCH_CHARS: usize = 256;
const MAX_BATCH_SIZE: usize = 1_000;
const MAX_QUERY_LIMIT: u32 = 1_000;
const MILLIS_PER_DAY: i64 = 86_400_000;
const MAX_RETENTION_DAYS: u32 = 3_650;
const MAX_STORED_BYTES: u64 = i64::MAX as u64;

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TrashId(String);

impl TrashId {
    pub fn parse(value: impl Into<String>) -> Result<Self, OrbitError> {
        let value = value.into();
        let trimmed = value.trim();
        let valid = !trimmed.is_empty()
            && trimmed.chars().count() <= MAX_TRASH_ID_CHARS
            && !trimmed
                .chars()
                .any(|character| character.is_control() || character.is_whitespace());
        if !valid {
            return Err(OrbitError::invalid_argument("回收站条目标识格式无效"));
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub fn generate() -> Self {
        Self(format!("trash_{}", Uuid::new_v4()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TrashId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("TrashId").field(&self.0).finish()
    }
}

impl fmt::Display for TrashId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for TrashId {
    type Err = OrbitError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrashKind {
    File,
    Directory,
    Note,
    Link,
    Other,
}

impl TrashKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Directory => "directory",
            Self::Note => "note",
            Self::Link => "link",
            Self::Other => "other",
        }
    }

    pub fn parse(value: &str) -> Result<Self, OrbitError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "file" => Ok(Self::File),
            "directory" | "dir" | "folder" => Ok(Self::Directory),
            "note" | "markdown" => Ok(Self::Note),
            "link" | "symlink" => Ok(Self::Link),
            "other" => Ok(Self::Other),
            _ => Err(OrbitError::invalid_argument("不支持的回收站条目类型")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrashSort {
    #[default]
    Newest,
    Oldest,
    Largest,
    Smallest,
    ExpiringSoonest,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TrashSourceFilter {
    #[default]
    Any,
    LocalOnly,
    Node(MachineId),
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct TrashQuery {
    pub search: Option<String>,
    pub kinds: Vec<TrashKind>,
    pub source: TrashSourceFilter,
    pub tags: Vec<String>,
    pub deleted_from: Option<i64>,
    pub deleted_to: Option<i64>,
    pub expires_before: Option<i64>,
    pub sort: TrashSort,
    pub limit: Option<u32>,
    pub offset: u32,
}

impl TrashQuery {
    pub fn validate(&self) -> Result<(), OrbitError> {
        if let Some(search) = &self.search
            && (search.chars().count() > MAX_SEARCH_CHARS || search.contains('\0'))
        {
            return Err(OrbitError::invalid_argument("回收站搜索词格式无效"));
        }
        if self
            .deleted_from
            .zip(self.deleted_to)
            .is_some_and(|(from, to)| from > to)
        {
            return Err(OrbitError::invalid_argument("回收站日期范围无效"));
        }
        if self.deleted_from.is_some_and(|value| value <= 0)
            || self.deleted_to.is_some_and(|value| value <= 0)
            || self.expires_before.is_some_and(|value| value <= 0)
        {
            return Err(OrbitError::invalid_argument("回收站筛选时间必须为正数"));
        }
        normalize_tags(&self.tags)?;
        if self.limit.is_some_and(|limit| limit > MAX_QUERY_LIMIT) {
            return Err(OrbitError::invalid_argument(format!(
                "单次最多查询 {MAX_QUERY_LIMIT} 条回收站记录"
            )));
        }
        Ok(())
    }

    pub fn normalized_tags(&self) -> Result<Vec<String>, OrbitError> {
        normalize_tags(&self.tags)
            .map(|tags| tags.into_iter().map(|tag| tag.to_lowercase()).collect())
    }

    pub fn normalized_search(&self) -> Option<String> {
        self.search
            .as_deref()
            .map(str::trim)
            .filter(|search| !search.is_empty())
            .map(str::to_owned)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashPolicy {
    pub retention_days: u32,
    pub max_total_bytes: Option<u64>,
    pub max_entries: Option<u32>,
    pub auto_purge_expired: bool,
    pub updated_at: i64,
}

impl Default for TrashPolicy {
    fn default() -> Self {
        Self {
            retention_days: 30,
            max_total_bytes: Some(5 * 1024 * 1024 * 1024),
            max_entries: Some(5_000),
            auto_purge_expired: true,
            updated_at: 0,
        }
    }
}

impl TrashPolicy {
    pub fn validate(&self) -> Result<(), OrbitError> {
        if self.retention_days == 0 || self.retention_days > MAX_RETENTION_DAYS {
            return Err(OrbitError::invalid_argument(format!(
                "回收站保留天数必须在 1-{MAX_RETENTION_DAYS} 之间"
            )));
        }
        if self.max_entries == Some(0) {
            return Err(OrbitError::invalid_argument(
                "回收站容量条数必须大于 0，或留空表示不限制",
            ));
        }
        if self
            .max_total_bytes
            .is_some_and(|bytes| bytes > MAX_STORED_BYTES)
        {
            return Err(OrbitError::invalid_argument("回收站容量上限超出支持范围"));
        }
        Ok(())
    }

    pub fn expiry_for(&self, deleted_at: i64) -> Result<i64, OrbitError> {
        self.validate()?;
        if deleted_at <= 0 {
            return Err(OrbitError::invalid_argument("删除时间必须为正数"));
        }
        let delta = i64::from(self.retention_days)
            .checked_mul(MILLIS_PER_DAY)
            .ok_or_else(|| OrbitError::invalid_argument("回收站保留时间超出范围"))?;
        deleted_at
            .checked_add(delta)
            .ok_or_else(|| OrbitError::invalid_argument("回收站到期时间超出范围"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashRestoreConflict {
    Fail,
    Rename,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrashRestorePolicy {
    pub conflict: TrashRestoreConflict,
}

impl Default for TrashRestorePolicy {
    fn default() -> Self {
        Self {
            conflict: TrashRestoreConflict::Fail,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TrashDeletePolicy {
    #[default]
    Immediate,
    ExpiredOnly {
        now: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrashBatchAction {
    Added,
    Restored,
    Purged,
    Expired,
    Evicted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrashBatchErrorCode {
    InvalidEntry,
    InvalidPath,
    RootProtected,
    PathTraversal,
    Duplicate,
    NotFound,
    Conflict,
    NotExpired,
    LimitExceeded,
    Storage,
}

impl TrashBatchErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidEntry => "INVALID_ENTRY",
            Self::InvalidPath => "INVALID_PATH",
            Self::RootProtected => "ROOT_PROTECTED",
            Self::PathTraversal => "PATH_TRAVERSAL",
            Self::Duplicate => "DUPLICATE",
            Self::NotFound => "NOT_FOUND",
            Self::Conflict => "CONFLICT",
            Self::NotExpired => "NOT_EXPIRED",
            Self::LimitExceeded => "LIMIT_EXCEEDED",
            Self::Storage => "STORAGE",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TrashEntry {
    pub id: TrashId,
    pub kind: TrashKind,
    pub original_path: String,
    pub stored_relative_path: String,
    pub size_bytes: u64,
    pub deleted_at: i64,
    pub expires_at: Option<i64>,
    pub source_node_id: Option<MachineId>,
    pub tags: Vec<String>,
    pub remark: String,
}

impl TrashEntry {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: TrashId,
        kind: TrashKind,
        original_path: impl AsRef<str>,
        stored_relative_path: impl AsRef<str>,
        size_bytes: u64,
        deleted_at: i64,
        expires_at: Option<i64>,
        source_node_id: Option<MachineId>,
        tags: impl IntoIterator<Item = impl AsRef<str>>,
        remark: impl AsRef<str>,
    ) -> Result<Self, OrbitError> {
        let original_path = normalize_trash_original_path(original_path.as_ref())?;
        let stored_relative_path = normalize_trash_relative_path(stored_relative_path.as_ref())?;
        let entry = Self {
            id,
            kind,
            original_path,
            stored_relative_path,
            size_bytes,
            deleted_at,
            expires_at,
            source_node_id,
            tags: normalize_tags(tags)?,
            remark: remark.as_ref().to_owned(),
        };
        entry.validate()?;
        Ok(entry)
    }

    pub fn validate(&self) -> Result<(), OrbitError> {
        if self.size_bytes > MAX_STORED_BYTES {
            return Err(OrbitError::invalid_argument("回收站条目大小超出支持范围"));
        }
        normalize_trash_original_path(&self.original_path)?;
        normalize_trash_relative_path(&self.stored_relative_path)?;
        if self.deleted_at <= 0 {
            return Err(OrbitError::invalid_argument("删除时间必须为正数"));
        }
        if self
            .expires_at
            .is_some_and(|expires| expires < self.deleted_at)
        {
            return Err(OrbitError::invalid_argument("到期时间不能早于删除时间"));
        }
        normalize_tags(&self.tags)?;
        if self.remark.chars().count() > MAX_REMARK_CHARS
            || self
                .remark
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
        {
            return Err(OrbitError::invalid_argument("回收站备注格式无效"));
        }
        Ok(())
    }

    pub fn is_expired(&self, now: i64) -> bool {
        self.expires_at.is_some_and(|expires| expires <= now)
    }

    pub fn contains_tags(&self, required: &[String]) -> bool {
        required
            .iter()
            .all(|required| self.tags.iter().any(|tag| tag.to_lowercase() == *required))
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
            self.original_path,
            self.stored_relative_path,
            self.source_node_id
                .as_ref()
                .map(MachineId::as_str)
                .unwrap_or_default(),
            self.tags.join("\n"),
            self.remark
        )
        .to_lowercase();
        terms.iter().all(|term| metadata.contains(term))
    }

    pub fn with_policy_expiry(mut self, policy: &TrashPolicy) -> Result<Self, OrbitError> {
        if self.expires_at.is_none() {
            self.expires_at = Some(policy.expiry_for(self.deleted_at)?);
        }
        self.validate()?;
        Ok(self)
    }
}

impl fmt::Debug for TrashEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TrashEntry")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("original_path", &"[REDACTED]")
            .field("stored_relative_path", &"[REDACTED]")
            .field("size_bytes", &self.size_bytes)
            .field("deleted_at", &self.deleted_at)
            .field("expires_at", &self.expires_at)
            .field(
                "source_node_id",
                &self.source_node_id.as_ref().map(|_| "[REDACTED]"),
            )
            .field("tags", &"[REDACTED]")
            .field("remark", &"[REDACTED]")
            .finish()
    }
}

pub fn normalize_trash_original_path(value: &str) -> Result<String, OrbitError> {
    let value = value.trim().trim_end_matches(['/', '\\']);
    if value.is_empty() {
        return Err(OrbitError::invalid_argument("回收站原路径格式无效"));
    }
    validate_generic_path(value, MAX_ORIGINAL_PATH_CHARS)?;
    let components = path_components(value);
    if is_root_path(value, &components) {
        return Err(OrbitError::invalid_argument("不允许删除或恢复根目录"));
    }
    reject_traversal(&components)?;
    Ok(value.to_owned())
}

pub fn normalize_trash_relative_path(value: &str) -> Result<String, OrbitError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(OrbitError::invalid_argument("回收站存储相对路径格式无效"));
    }
    validate_generic_path(value, MAX_STORED_PATH_CHARS)?;
    if value.starts_with('/')
        || value.starts_with('\\')
        || value.contains(':')
        || is_windows_drive_path(value)
    {
        return Err(OrbitError::invalid_argument(
            "回收站存储路径必须是安全相对路径",
        ));
    }
    let raw_components = value.split(['/', '\\']).collect::<Vec<_>>();
    if raw_components.iter().any(|component| component.is_empty()) {
        return Err(OrbitError::invalid_argument("回收站存储相对路径格式无效"));
    }
    reject_traversal(&raw_components)?;
    Ok(raw_components.join("/"))
}

pub fn validate_trash_restore_destination(value: &str) -> Result<String, OrbitError> {
    normalize_trash_original_path(value)
}

fn validate_generic_path(value: &str, max_chars: usize) -> Result<(), OrbitError> {
    if value.chars().count() > max_chars
        || value
            .chars()
            .any(|character| character.is_control() || character == '\0')
    {
        return Err(OrbitError::invalid_argument("回收站路径格式无效"));
    }
    Ok(())
}

fn path_components(value: &str) -> Vec<&str> {
    value
        .split(['/', '\\'])
        .filter(|component| !component.is_empty())
        .collect()
}

fn is_root_path(value: &str, components: &[&str]) -> bool {
    if components.is_empty() {
        return true;
    }
    if value == "~" || value == "." || value == ".." {
        return true;
    }
    let is_unc = value.starts_with("\\\\") || value.starts_with("//");
    (is_unc && components.len() <= 2)
        || (is_windows_drive_path(value)
            && (components.len() == 1 || components[1..].iter().all(|component| *component == ".")))
}

fn is_windows_drive_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'/' | b'\\'))
}

fn reject_traversal(components: &[&str]) -> Result<(), OrbitError> {
    if components
        .iter()
        .any(|component| matches!(*component, "." | ".."))
    {
        return Err(OrbitError::invalid_argument(
            "回收站路径不能包含上级目录或当前目录片段",
        ));
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
pub struct TrashBatchAddRequest {
    pub entries: Vec<TrashEntry>,
}

impl TrashBatchAddRequest {
    pub fn validate(&self) -> Result<(), OrbitError> {
        if self.entries.len() > MAX_BATCH_SIZE {
            return Err(OrbitError::invalid_argument(format!(
                "单次最多加入 {MAX_BATCH_SIZE} 条回收站记录"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TrashBatchRestoreRequest {
    pub ids: Vec<TrashId>,
    pub policy: TrashRestorePolicy,
    pub occupied_paths: Vec<String>,
}

impl TrashBatchRestoreRequest {
    pub fn validate(&self) -> Result<(), OrbitError> {
        if self.ids.len() > MAX_BATCH_SIZE {
            return Err(OrbitError::invalid_argument(format!(
                "单次最多恢复 {MAX_BATCH_SIZE} 条回收站记录"
            )));
        }
        if self.occupied_paths.len() > MAX_BATCH_SIZE {
            return Err(OrbitError::invalid_argument("目标路径列表过大"));
        }
        for path in &self.occupied_paths {
            validate_generic_path(path, MAX_ORIGINAL_PATH_CHARS)?;
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TrashBatchDeleteRequest {
    pub ids: Vec<TrashId>,
    pub policy: TrashDeletePolicy,
}

impl TrashBatchDeleteRequest {
    pub fn validate(&self) -> Result<(), OrbitError> {
        if self.ids.len() > MAX_BATCH_SIZE {
            return Err(OrbitError::invalid_argument(format!(
                "单次最多删除 {MAX_BATCH_SIZE} 条回收站记录"
            )));
        }
        if matches!(self.policy, TrashDeletePolicy::ExpiredOnly { now } if now <= 0) {
            return Err(OrbitError::invalid_argument("清理时间必须为正数"));
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TrashBatchSuccess {
    pub id: TrashId,
    pub action: TrashBatchAction,
    pub destination_path: Option<String>,
}

impl fmt::Debug for TrashBatchSuccess {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TrashBatchSuccess")
            .field("id", &self.id)
            .field("action", &self.action)
            .field(
                "destination_path",
                &self.destination_path.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashBatchFailure {
    pub id: Option<TrashId>,
    pub code: TrashBatchErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashBatchResult {
    pub requested: usize,
    pub succeeded: Vec<TrashBatchSuccess>,
    pub failed: Vec<TrashBatchFailure>,
}

impl TrashBatchResult {
    pub fn empty() -> Self {
        Self {
            requested: 0,
            succeeded: Vec::new(),
            failed: Vec::new(),
        }
    }

    pub fn new(requested: usize) -> Self {
        Self {
            requested,
            succeeded: Vec::new(),
            failed: Vec::new(),
        }
    }

    pub fn is_complete_success(&self) -> bool {
        self.failed.is_empty() && self.succeeded.len() == self.requested
    }

    pub fn push_success(
        &mut self,
        id: TrashId,
        action: TrashBatchAction,
        destination_path: Option<String>,
    ) {
        self.succeeded.push(TrashBatchSuccess {
            id,
            action,
            destination_path,
        });
    }

    pub fn push_failure(
        &mut self,
        id: Option<TrashId>,
        code: TrashBatchErrorCode,
        message: impl Into<String>,
    ) {
        self.failed.push(TrashBatchFailure {
            id,
            code,
            message: message.into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> TrashEntry {
        TrashEntry::new(
            TrashId::parse("trash-a").expect("id"),
            TrashKind::File,
            "/srv/app/config.yml",
            "files/2027/01/config.yml",
            128,
            1_000,
            Some(2_000),
            Some(MachineId::parse("edge-01").expect("node")),
            ["prod", "PROD", "config"],
            "包含 private-remark",
        )
        .expect("entry")
    }

    #[test]
    fn paths_reject_roots_traversal_and_unsafe_relative_forms() {
        for root in ["/", "\\", "~", "C:\\", "C:/", "\\\\server\\share\\"] {
            let error = normalize_trash_original_path(root)
                .expect_err("root")
                .to_string();
            assert!(!error.contains("server"));
        }
        for path in ["/srv/../secret", "/srv/./secret", "C:\\a\\..\\secret"] {
            assert!(normalize_trash_original_path(path).is_err());
        }
        for relative in [
            "",
            "/absolute",
            "\\absolute",
            "../secret",
            "a/../secret",
            "a//secret",
            "C:\\secret",
            "a/secret:stream",
        ] {
            assert!(normalize_trash_relative_path(relative).is_err());
        }
        assert_eq!(
            normalize_trash_relative_path("files\\2027\\config.yml").expect("relative"),
            "files/2027/config.yml"
        );
        assert_eq!(
            normalize_trash_original_path("/srv/app/config.yml").expect("original"),
            "/srv/app/config.yml"
        );
    }

    #[test]
    fn entry_debug_and_errors_redact_paths_remarks_and_tags() {
        let entry = entry();
        let debug = format!("{entry:?}");
        for sensitive in [
            "/srv/app/config.yml",
            "files/2027/01/config.yml",
            "private-remark",
            "\"prod\"",
            "edge-01",
        ] {
            assert!(!debug.contains(sensitive), "Debug leaked {sensitive}");
        }
        assert!(debug.contains("[REDACTED]"));
        let error = TrashEntry::new(
            TrashId::parse("trash-b").expect("id"),
            TrashKind::File,
            "/srv/../private-token",
            "files/private-token",
            1,
            1,
            None,
            None,
            std::iter::empty::<&str>(),
            "private-remark",
        )
        .expect_err("traversal");
        assert!(!error.to_string().contains("private-token"));
        assert!(!error.to_string().contains("private-remark"));
    }

    #[test]
    fn policy_query_and_entry_validation_work() {
        let mut entry = entry();
        assert!(entry.matches_search("edge-01 config private-remark"));
        assert!(entry.matches_search("/srv/app"));
        assert!(!entry.matches_search("missing"));
        assert!(entry.contains_tags(&["prod".to_owned(), "config".to_owned()]));
        assert!(entry.is_expired(2_000));
        assert!(!entry.is_expired(1_999));

        let policy = TrashPolicy {
            retention_days: 7,
            ..TrashPolicy::default()
        };
        entry.expires_at = None;
        let with_expiry = entry.with_policy_expiry(&policy).expect("expiry");
        assert_eq!(with_expiry.expires_at, Some(1_000 + 7 * MILLIS_PER_DAY));
        assert!(
            TrashPolicy {
                retention_days: 0,
                ..TrashPolicy::default()
            }
            .validate()
            .is_err()
        );

        let query = TrashQuery {
            deleted_from: Some(200),
            deleted_to: Some(100),
            ..TrashQuery::default()
        };
        assert!(query.validate().is_err());
        let mut query = TrashQuery {
            tags: vec![" PROD ".to_owned(), "prod".to_owned()],
            limit: Some(10),
            ..TrashQuery::default()
        };
        assert_eq!(
            query.normalized_tags().expect("tags"),
            vec!["prod".to_owned()]
        );
        query.limit = Some(MAX_QUERY_LIMIT + 1);
        assert!(query.validate().is_err());
    }

    #[test]
    fn batch_result_tracks_partial_success_and_redacts_destination() {
        let mut result = TrashBatchResult::new(2);
        result.push_success(
            TrashId::parse("trash-a").expect("id"),
            TrashBatchAction::Restored,
            Some("/srv/private-destination".to_owned()),
        );
        result.push_failure(
            Some(TrashId::parse("trash-b").expect("id")),
            TrashBatchErrorCode::Conflict,
            "目标已存在",
        );
        assert!(!result.is_complete_success());
        assert!(!format!("{result:?}").contains("/srv/private-destination"));
    }
}

use std::collections::HashSet;

use orbit_domain::{
    ErrorCode, MachineId, OrbitError, TrashBatchAction, TrashBatchAddRequest,
    TrashBatchDeleteRequest, TrashBatchErrorCode, TrashBatchRestoreRequest, TrashBatchResult,
    TrashDeletePolicy, TrashEntry, TrashId, TrashKind, TrashPolicy, TrashQuery,
    TrashRestoreConflict, TrashSort, TrashSourceFilter, normalize_tags,
    normalize_trash_original_path, normalize_trash_relative_path,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::repository::SqliteWorkspace;

const TRASH_COLUMNS: &str = "
    id, kind, original_path, stored_relative_path, size_bytes,
    deleted_at_ms, expires_at_ms, source_node_id, tags_json, remark
";

impl SqliteWorkspace {
    pub fn list_trash(&self, query: &TrashQuery) -> Result<Vec<TrashEntry>, OrbitError> {
        self.require_workspace_access()?;
        query.validate()?;
        let storage = self.note_storage()?;
        let mut sql = format!("SELECT {TRASH_COLUMNS} FROM trash_entries WHERE 1 = 1");
        let mut values = Vec::<rusqlite::types::Value>::new();

        if !query.kinds.is_empty() {
            sql.push_str(" AND kind IN (");
            for (index, kind) in query.kinds.iter().enumerate() {
                if index > 0 {
                    sql.push(',');
                }
                sql.push('?');
                values.push(kind.as_str().to_owned().into());
            }
            sql.push(')');
        }
        match &query.source {
            TrashSourceFilter::Any => {}
            TrashSourceFilter::LocalOnly => sql.push_str(" AND source_node_id IS NULL"),
            TrashSourceFilter::Node(node) => {
                sql.push_str(" AND source_node_id = ?");
                values.push(node.as_str().to_owned().into());
            }
        }
        if let Some(deleted_from) = query.deleted_from {
            sql.push_str(" AND deleted_at_ms >= ?");
            values.push(deleted_from.into());
        }
        if let Some(deleted_to) = query.deleted_to {
            sql.push_str(" AND deleted_at_ms <= ?");
            values.push(deleted_to.into());
        }
        if let Some(expires_before) = query.expires_before {
            sql.push_str(" AND expires_at_ms IS NOT NULL AND expires_at_ms <= ?");
            values.push(expires_before.into());
        }
        sql.push_str(match query.sort {
            TrashSort::Newest => " ORDER BY deleted_at_ms DESC, id ASC",
            TrashSort::Oldest => " ORDER BY deleted_at_ms ASC, id ASC",
            TrashSort::Largest => " ORDER BY size_bytes DESC, deleted_at_ms DESC, id ASC",
            TrashSort::Smallest => " ORDER BY size_bytes ASC, deleted_at_ms DESC, id ASC",
            TrashSort::ExpiringSoonest => {
                " ORDER BY expires_at_ms IS NULL ASC, expires_at_ms ASC, deleted_at_ms DESC, id ASC"
            }
        });

        let mut statement = storage.conn.prepare(&sql).map_err(trash_sql_error)?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(values.iter()), map_trash_row)
            .map_err(trash_sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(trash_sql_error)?;
        let search = query.normalized_search();
        let required_tags = query.normalized_tags()?;
        let mut entries = Vec::new();
        for row in rows {
            let entry = decode_trash_row(row)?;
            if search
                .as_deref()
                .is_none_or(|search| entry.matches_search(search))
                && entry.contains_tags(&required_tags)
            {
                entries.push(entry);
            }
        }
        let offset = usize::try_from(query.offset).unwrap_or(usize::MAX);
        let limit = query.limit.map_or(usize::MAX, |limit| {
            usize::try_from(limit).unwrap_or(usize::MAX)
        });
        Ok(entries.into_iter().skip(offset).take(limit).collect())
    }

    pub fn get_trash_entry(&self, id: &TrashId) -> Result<Option<TrashEntry>, OrbitError> {
        self.require_workspace_access()?;
        let storage = self.note_storage()?;
        fetch_trash_entry(&storage.conn, id)
    }

    pub fn add_trash_entries(
        &self,
        request: TrashBatchAddRequest,
    ) -> Result<TrashBatchResult, OrbitError> {
        self.require_workspace_access()?;
        request.validate()?;
        let requested = request.entries.len();
        let mut result = TrashBatchResult::new(requested);
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(trash_sql_error)?;
        let policy = load_trash_policy(&tx)?;
        let mut seen_ids = HashSet::new();
        let mut seen_paths = HashSet::new();

        for entry in request.entries {
            let id = entry.id.clone();
            let entry = match normalize_entry_for_storage(entry)
                .and_then(|entry| entry.with_policy_expiry(&policy))
            {
                Ok(entry) => entry,
                Err(error) => {
                    result.push_failure(Some(id), classify_entry_error(&error), "回收站条目无效");
                    continue;
                }
            };
            if !seen_ids.insert(entry.id.as_str().to_owned())
                || !seen_paths.insert(path_key(&entry.stored_relative_path))
                || trash_id_exists(&tx, &entry.id)?
                || trash_stored_path_exists(&tx, &entry.stored_relative_path)?
            {
                result.push_failure(
                    Some(entry.id),
                    TrashBatchErrorCode::Duplicate,
                    "回收站条目已存在或标识重复",
                );
                continue;
            }
            let tags_json = serde_json::to_string(&entry.tags)
                .map_err(|_| trash_internal("TRASH_TAGS_ENCODE", "无法编码回收站标签"))?;
            let size_bytes = i64::try_from(entry.size_bytes)
                .map_err(|_| trash_internal("TRASH_ENTRY_INVALID", "回收站条目大小无效"))?;
            tx.execute(
                "INSERT INTO trash_entries(
                    id, kind, original_path, stored_relative_path, size_bytes,
                    deleted_at_ms, expires_at_ms, source_node_id, tags_json, remark
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    entry.id.as_str(),
                    entry.kind.as_str(),
                    &entry.original_path,
                    &entry.stored_relative_path,
                    size_bytes,
                    entry.deleted_at,
                    entry.expires_at,
                    entry.source_node_id.as_ref().map(MachineId::as_str),
                    tags_json,
                    &entry.remark,
                ],
            )
            .map_err(trash_sql_error)?;
            result.push_success(entry.id, TrashBatchAction::Added, None);
        }
        tx.commit().map_err(trash_sql_error)?;
        Ok(result)
    }

    pub fn restore_trash_entries(
        &self,
        request: TrashBatchRestoreRequest,
    ) -> Result<TrashBatchResult, OrbitError> {
        self.require_workspace_access()?;
        request.validate()?;
        let mut result = TrashBatchResult::new(request.ids.len());
        let mut occupied = request
            .occupied_paths
            .iter()
            .map(|path| path_key(path.trim()))
            .collect::<HashSet<_>>();
        let mut seen_ids = HashSet::new();
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(trash_sql_error)?;

        for id in request.ids {
            if !seen_ids.insert(id.as_str().to_owned()) {
                result.push_failure(
                    Some(id),
                    TrashBatchErrorCode::Duplicate,
                    "批量请求包含重复标识",
                );
                continue;
            }
            let Some(entry) = fetch_trash_entry(&tx, &id)? else {
                result.push_failure(Some(id), TrashBatchErrorCode::NotFound, "回收站条目不存在");
                continue;
            };
            let destination = match request.policy.conflict {
                TrashRestoreConflict::Fail => {
                    if occupied.contains(&path_key(&entry.original_path)) {
                        result.push_failure(
                            Some(id),
                            TrashBatchErrorCode::Conflict,
                            "恢复目标已存在",
                        );
                        continue;
                    }
                    entry.original_path.clone()
                }
                TrashRestoreConflict::Rename => {
                    let Some(destination) = unique_restored_path(&entry.original_path, &occupied)
                    else {
                        result.push_failure(
                            Some(id),
                            TrashBatchErrorCode::LimitExceeded,
                            "无法生成唯一的恢复路径",
                        );
                        continue;
                    };
                    destination
                }
            };
            let deleted = tx
                .execute(
                    "DELETE FROM trash_entries WHERE id = ?1",
                    params![id.as_str()],
                )
                .map_err(trash_sql_error)?;
            if deleted != 1 {
                result.push_failure(Some(id), TrashBatchErrorCode::NotFound, "回收站条目不存在");
                continue;
            }
            occupied.insert(path_key(&destination));
            result.push_success(id, TrashBatchAction::Restored, Some(destination));
        }
        tx.commit().map_err(trash_sql_error)?;
        Ok(result)
    }

    pub fn delete_trash_entries(
        &self,
        request: TrashBatchDeleteRequest,
    ) -> Result<TrashBatchResult, OrbitError> {
        self.require_workspace_access()?;
        request.validate()?;
        let mut result = TrashBatchResult::new(request.ids.len());
        let mut seen_ids = HashSet::new();
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(trash_sql_error)?;

        for id in request.ids {
            if !seen_ids.insert(id.as_str().to_owned()) {
                result.push_failure(
                    Some(id),
                    TrashBatchErrorCode::Duplicate,
                    "批量请求包含重复标识",
                );
                continue;
            }
            let Some(entry) = fetch_trash_entry(&tx, &id)? else {
                result.push_failure(Some(id), TrashBatchErrorCode::NotFound, "回收站条目不存在");
                continue;
            };
            if let TrashDeletePolicy::ExpiredOnly { now } = request.policy
                && !entry.is_expired(now)
            {
                result.push_failure(
                    Some(id),
                    TrashBatchErrorCode::NotExpired,
                    "回收站条目尚未到期",
                );
                continue;
            }
            tx.execute(
                "DELETE FROM trash_entries WHERE id = ?1",
                params![id.as_str()],
            )
            .map_err(trash_sql_error)?;
            result.push_success(id, TrashBatchAction::Purged, None);
        }
        tx.commit().map_err(trash_sql_error)?;
        Ok(result)
    }

    pub fn cleanup_expired_trash(&self, now: i64) -> Result<TrashBatchResult, OrbitError> {
        if now <= 0 {
            return Err(OrbitError::invalid_argument("清理时间必须为正数"));
        }
        self.require_workspace_access()?;
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(trash_sql_error)?;
        let ids = expired_trash_ids(&tx, now)?;
        let mut result = TrashBatchResult::new(ids.len());
        for id in ids {
            tx.execute(
                "DELETE FROM trash_entries WHERE id = ?1",
                params![id.as_str()],
            )
            .map_err(trash_sql_error)?;
            result.push_success(id, TrashBatchAction::Expired, None);
        }
        tx.commit().map_err(trash_sql_error)?;
        Ok(result)
    }

    pub fn enforce_trash_policy(&self, now: i64) -> Result<TrashBatchResult, OrbitError> {
        if now <= 0 {
            return Err(OrbitError::invalid_argument("清理时间必须为正数"));
        }
        self.require_workspace_access()?;
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(trash_sql_error)?;
        let policy = load_trash_policy(&tx)?;
        let mut result = TrashBatchResult::empty();
        if policy.auto_purge_expired {
            for id in expired_trash_ids(&tx, now)? {
                tx.execute(
                    "DELETE FROM trash_entries WHERE id = ?1",
                    params![id.as_str()],
                )
                .map_err(trash_sql_error)?;
                result.push_success(id, TrashBatchAction::Expired, None);
            }
        }

        let rows = {
            let mut statement = tx
                .prepare(
                    "SELECT id, size_bytes FROM trash_entries
                     ORDER BY deleted_at_ms ASC, id ASC",
                )
                .map_err(trash_sql_error)?;
            statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
                .map_err(trash_sql_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(trash_sql_error)?
        };
        let mut remaining_count = u64::try_from(rows.len()).unwrap_or(u64::MAX);
        let mut remaining_bytes = 0_u128;
        for (_, size) in &rows {
            remaining_bytes =
                remaining_bytes.saturating_add(u128::try_from((*size).max(0)).unwrap_or(0));
        }
        for (raw_id, raw_size) in rows {
            let beyond_entries = policy
                .max_entries
                .is_some_and(|limit| remaining_count > u64::from(limit));
            let beyond_bytes = policy
                .max_total_bytes
                .is_some_and(|limit| remaining_bytes > u128::from(limit));
            if !beyond_entries && !beyond_bytes {
                break;
            }
            let id = TrashId::parse(raw_id)
                .map_err(|_| trash_internal("TRASH_CORRUPT_ID", "回收站条目标识损坏"))?;
            tx.execute(
                "DELETE FROM trash_entries WHERE id = ?1",
                params![id.as_str()],
            )
            .map_err(trash_sql_error)?;
            remaining_count = remaining_count.saturating_sub(1);
            remaining_bytes =
                remaining_bytes.saturating_sub(u128::try_from(raw_size.max(0)).unwrap_or(0));
            result.push_success(id, TrashBatchAction::Evicted, None);
        }
        result.requested = result.succeeded.len();
        tx.commit().map_err(trash_sql_error)?;
        Ok(result)
    }

    pub fn trash_policy(&self) -> Result<TrashPolicy, OrbitError> {
        self.require_workspace_access()?;
        let storage = self.note_storage()?;
        load_trash_policy(&storage.conn)
    }

    pub fn save_trash_policy(
        &self,
        policy: TrashPolicy,
        now: i64,
    ) -> Result<TrashPolicy, OrbitError> {
        if now <= 0 {
            return Err(OrbitError::invalid_argument("策略更新时间必须为正数"));
        }
        policy.validate()?;
        self.require_workspace_access()?;
        let mut policy = policy;
        policy.updated_at = now;
        let max_bytes = policy
            .max_total_bytes
            .map(i64::try_from)
            .transpose()
            .map_err(|_| trash_internal("TRASH_POLICY_INVALID", "回收站容量上限无效"))?;
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(trash_sql_error)?;
        tx.execute(
            "INSERT INTO trash_policies(
                scope, retention_days, max_total_bytes, max_entries,
                auto_purge_expired, updated_at_ms
             ) VALUES ('default', ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(scope) DO UPDATE SET
                retention_days = excluded.retention_days,
                max_total_bytes = excluded.max_total_bytes,
                max_entries = excluded.max_entries,
                auto_purge_expired = excluded.auto_purge_expired,
                updated_at_ms = excluded.updated_at_ms",
            params![
                i64::from(policy.retention_days),
                max_bytes,
                policy.max_entries.map(i64::from),
                i64::from(policy.auto_purge_expired),
                policy.updated_at,
            ],
        )
        .map_err(trash_sql_error)?;
        tx.commit().map_err(trash_sql_error)?;
        Ok(policy)
    }
}

struct TrashRow {
    id: String,
    kind: String,
    original_path: String,
    stored_relative_path: String,
    size_bytes: i64,
    deleted_at: i64,
    expires_at: Option<i64>,
    source_node_id: Option<String>,
    tags_json: String,
    remark: String,
}

fn map_trash_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrashRow> {
    Ok(TrashRow {
        id: row.get(0)?,
        kind: row.get(1)?,
        original_path: row.get(2)?,
        stored_relative_path: row.get(3)?,
        size_bytes: row.get(4)?,
        deleted_at: row.get(5)?,
        expires_at: row.get(6)?,
        source_node_id: row.get(7)?,
        tags_json: row.get(8)?,
        remark: row.get(9)?,
    })
}

fn decode_trash_row(row: TrashRow) -> Result<TrashEntry, OrbitError> {
    let id = TrashId::parse(row.id)
        .map_err(|_| trash_internal("TRASH_CORRUPT_ID", "回收站条目标识损坏"))?;
    let kind = TrashKind::parse(&row.kind)
        .map_err(|_| trash_internal("TRASH_CORRUPT_KIND", "回收站条目类型损坏"))?;
    let original_path = normalize_trash_original_path(&row.original_path)
        .map_err(|_| trash_internal("TRASH_CORRUPT_PATH", "回收站原路径损坏"))?;
    let stored_relative_path = normalize_trash_relative_path(&row.stored_relative_path)
        .map_err(|_| trash_internal("TRASH_CORRUPT_PATH", "回收站存储路径损坏"))?;
    let source_node_id = row
        .source_node_id
        .map(MachineId::parse)
        .transpose()
        .map_err(|_| trash_internal("TRASH_CORRUPT_SOURCE", "回收站来源节点损坏"))?;
    let tags = serde_json::from_str::<Vec<String>>(&row.tags_json)
        .map_err(|_| trash_internal("TRASH_CORRUPT_TAGS", "回收站标签损坏"))?;
    let tags =
        normalize_tags(tags).map_err(|_| trash_internal("TRASH_CORRUPT_TAGS", "回收站标签损坏"))?;
    let size_bytes = u64::try_from(row.size_bytes)
        .map_err(|_| trash_internal("TRASH_CORRUPT_ENTRY", "回收站条目大小损坏"))?;
    let entry = TrashEntry {
        id,
        kind,
        original_path,
        stored_relative_path,
        size_bytes,
        deleted_at: row.deleted_at,
        expires_at: row.expires_at,
        source_node_id,
        tags,
        remark: row.remark,
    };
    entry
        .validate()
        .map_err(|_| trash_internal("TRASH_CORRUPT_ENTRY", "回收站条目损坏"))?;
    Ok(entry)
}

fn normalize_entry_for_storage(mut entry: TrashEntry) -> Result<TrashEntry, OrbitError> {
    entry.original_path = normalize_trash_original_path(&entry.original_path)?;
    entry.stored_relative_path = normalize_trash_relative_path(&entry.stored_relative_path)?;
    entry.tags = normalize_tags(&entry.tags)?;
    entry.validate()?;
    Ok(entry)
}

fn fetch_trash_entry(
    connection: &Connection,
    id: &TrashId,
) -> Result<Option<TrashEntry>, OrbitError> {
    let row = connection
        .query_row(
            &format!("SELECT {TRASH_COLUMNS} FROM trash_entries WHERE id = ?1"),
            params![id.as_str()],
            map_trash_row,
        )
        .optional()
        .map_err(trash_sql_error)?;
    row.map(decode_trash_row).transpose()
}

fn trash_id_exists(connection: &Connection, id: &TrashId) -> Result<bool, OrbitError> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM trash_entries WHERE id = ?1",
            params![id.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(trash_sql_error)?
        .is_some())
}

fn trash_stored_path_exists(
    connection: &Connection,
    stored_path: &str,
) -> Result<bool, OrbitError> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM trash_entries WHERE stored_relative_path = ?1",
            params![stored_path],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(trash_sql_error)?
        .is_some())
}

fn expired_trash_ids(connection: &Connection, now: i64) -> Result<Vec<TrashId>, OrbitError> {
    let mut statement = connection
        .prepare(
            "SELECT id FROM trash_entries
             WHERE expires_at_ms IS NOT NULL AND expires_at_ms <= ?1
             ORDER BY expires_at_ms ASC, id ASC",
        )
        .map_err(trash_sql_error)?;
    let raw_ids = statement
        .query_map(params![now], |row| row.get::<_, String>(0))
        .map_err(trash_sql_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(trash_sql_error)?;
    raw_ids
        .into_iter()
        .map(|raw| {
            TrashId::parse(raw)
                .map_err(|_| trash_internal("TRASH_CORRUPT_ID", "回收站条目标识损坏"))
        })
        .collect()
}

fn load_trash_policy(connection: &Connection) -> Result<TrashPolicy, OrbitError> {
    let row = connection
        .query_row(
            "SELECT retention_days, max_total_bytes, max_entries, auto_purge_expired, updated_at_ms
             FROM trash_policies WHERE scope = 'default'",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()
        .map_err(trash_sql_error)?;
    let Some((retention_days, max_total_bytes, max_entries, auto_purge_expired, updated_at)) = row
    else {
        return Ok(TrashPolicy::default());
    };
    if max_total_bytes.is_some_and(|value| value < 0) || max_entries.is_some_and(|value| value < 0)
    {
        return Err(trash_internal("TRASH_POLICY_CORRUPT", "回收站策略损坏"));
    }
    let policy = TrashPolicy {
        retention_days: u32::try_from(retention_days).unwrap_or(0),
        max_total_bytes: max_total_bytes.map(|value| u64::try_from(value).unwrap_or(0)),
        max_entries: max_entries.map(|value| u32::try_from(value).unwrap_or(0)),
        auto_purge_expired: auto_purge_expired != 0,
        updated_at,
    };
    policy
        .validate()
        .map_err(|_| trash_internal("TRASH_POLICY_CORRUPT", "回收站策略损坏"))?;
    Ok(policy)
}

fn path_key(path: &str) -> String {
    let normalized = path.trim().replace('\\', "/");
    let windows_like = normalized.as_bytes().get(1) == Some(&b':')
        || normalized.starts_with("//")
        || path.contains('\\');
    if windows_like {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

fn unique_restored_path(original: &str, occupied: &HashSet<String>) -> Option<String> {
    for attempt in 1..=10_000_u32 {
        let candidate = restored_path_candidate(original, attempt);
        if !occupied.contains(&path_key(&candidate)) {
            return Some(candidate);
        }
    }
    None
}

fn restored_path_candidate(original: &str, attempt: u32) -> String {
    let (prefix, name) = match original.rfind(['/', '\\']) {
        Some(index) => original.split_at(index + 1),
        None => ("", original),
    };
    let (stem, extension) = name
        .rfind('.')
        .filter(|index| *index > 0)
        .map_or((name, ""), |index| name.split_at(index));
    let suffix = if attempt == 1 {
        "(restored)".to_owned()
    } else {
        format!("(restored {attempt})")
    };
    format!("{prefix}{stem} {suffix}{extension}")
}

fn classify_entry_error(error: &OrbitError) -> TrashBatchErrorCode {
    if error.message.contains("根目录") {
        TrashBatchErrorCode::RootProtected
    } else if error.message.contains("上级目录") || error.message.contains("当前目录") {
        TrashBatchErrorCode::PathTraversal
    } else if error.message.contains("路径") {
        TrashBatchErrorCode::InvalidPath
    } else {
        TrashBatchErrorCode::InvalidEntry
    }
}

fn trash_sql_error(error: rusqlite::Error) -> OrbitError {
    OrbitError::new(ErrorCode::Internal, format!("TRASH_SQLITE: {error}"), true)
}

fn trash_internal(code: &str, message: &str) -> OrbitError {
    OrbitError::new(ErrorCode::Internal, format!("{code}: {message}"), false)
}

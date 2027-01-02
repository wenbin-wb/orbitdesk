use orbit_domain::note::NoteFolderDeleteSummary;
use orbit_domain::{
    ErrorCode, Note, NoteFolder, NoteFolderId, NoteId, NoteInput, NoteQuery, NoteSort, NoteUpdate,
    OrbitError, SecretString, normalize_tags,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::repository::SqliteWorkspace;
use crate::vault::{SecretCodec, VaultError};

const NOTE_COLUMNS: &str = "
    id, title, summary, body_encrypted, folder_id, host_id, local_path,
    is_pinned, is_favorite, position, created_at_ms, updated_at_ms, last_viewed_at_ms
";

impl SqliteWorkspace {
    pub fn list_notes(&self, query: &NoteQuery) -> Result<Vec<Note>, OrbitError> {
        self.require_note_access()?;
        query.validate()?;
        let codec = self.note_codec();
        let storage = self.note_storage()?;
        let mut sql = format!("SELECT {NOTE_COLUMNS} FROM notes WHERE 1 = 1");
        let mut values = Vec::<rusqlite::types::Value>::new();

        if let Some(folder_id) = &query.folder_id {
            sql.push_str(" AND folder_id = ?");
            values.push(folder_id.as_str().to_owned().into());
        }
        if let Some(host_id) = query.normalized_host_id()? {
            sql.push_str(" AND host_id = ?");
            values.push(host_id.into());
        }
        if query.favorites_only {
            sql.push_str(" AND is_favorite = 1");
        }
        if let Some(tag) = query.normalized_tag()? {
            sql.push_str(
                " AND EXISTS (
                    SELECT 1 FROM note_tags
                    WHERE note_tags.note_id = notes.id
                      AND note_tags.tag = ? COLLATE NOCASE
                )",
            );
            values.push(tag.into());
        }

        let order = match query.sort {
            NoteSort::Recent => {
                "COALESCE(NULLIF(last_viewed_at_ms, 0), updated_at_ms) DESC, updated_at_ms DESC, id ASC"
            }
            NoteSort::Favorite => "is_favorite DESC, updated_at_ms DESC, id ASC",
            NoteSort::Updated => "updated_at_ms DESC, id ASC",
            NoteSort::Created => "created_at_ms DESC, id ASC",
            NoteSort::Title => "title COLLATE NOCASE ASC, updated_at_ms DESC, id ASC",
        };
        if query.pinned_first {
            sql.push_str(" ORDER BY is_pinned DESC, ");
        } else {
            sql.push_str(" ORDER BY ");
        }
        sql.push_str(order);

        let mut statement = storage.conn.prepare(&sql).map_err(note_sql_error)?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(values.iter()), map_note_row)
            .map_err(note_sql_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(note_sql_error)?;

        let search = query.normalized_search();
        let mut notes = Vec::new();
        for row in rows {
            let note = decode_note_row(&row, &codec, &storage.conn)?;
            if search
                .as_deref()
                .is_none_or(|search| note.matches_search(search))
            {
                notes.push(note);
            }
        }
        let offset = usize::try_from(query.offset).unwrap_or(usize::MAX);
        let limit = query.limit.map_or(usize::MAX, |limit| {
            usize::try_from(limit).unwrap_or(usize::MAX)
        });
        Ok(notes.into_iter().skip(offset).take(limit).collect())
    }

    pub fn get_note(&self, id: &NoteId) -> Result<Option<Note>, OrbitError> {
        self.require_note_access()?;
        let codec = self.note_codec();
        let storage = self.note_storage()?;
        get_note_from_connection(&storage.conn, id, &codec)
    }

    pub fn create_note(&self, input: NoteInput, now: i64) -> Result<Note, OrbitError> {
        self.create_note_with_id(NoteId::generate(), input, now)
    }

    pub fn create_note_with_id(
        &self,
        id: NoteId,
        input: NoteInput,
        now: i64,
    ) -> Result<Note, OrbitError> {
        self.require_note_access()?;
        let note = Note::create(id, input, now)?;
        let codec = self.note_codec();
        let encrypted_body = encrypt_body(&codec, &note.body)?;
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(note_sql_error)?;
        ensure_folder_exists(&tx, note.folder_id.as_ref())?;
        check_note_id_available(&tx, &note.id)?;
        tx.execute(
            "INSERT INTO notes(
                id, title, summary, body_encrypted, folder_id, host_id, local_path,
                is_pinned, is_favorite, position, created_at_ms, updated_at_ms,
                last_viewed_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                note.id.as_str(),
                &note.title,
                &note.summary,
                encrypted_body,
                note.folder_id.as_ref().map(NoteFolderId::as_str),
                &note.host_id,
                &note.local_path,
                i64::from(note.is_pinned),
                i64::from(note.is_favorite),
                note.position,
                note.created_at,
                note.updated_at,
                note.last_viewed_at,
            ],
        )
        .map_err(note_sql_error)?;
        replace_note_tags(&tx, &note.id, &note.tags)?;
        tx.commit().map_err(note_sql_error)?;
        Ok(note)
    }

    pub fn update_note(
        &self,
        id: &NoteId,
        update: NoteUpdate,
        now: i64,
    ) -> Result<Note, OrbitError> {
        self.require_note_access()?;
        let codec = self.note_codec();
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(note_sql_error)?;
        let mut note = get_note_from_connection(&tx, id, &codec)?
            .ok_or_else(|| OrbitError::not_found("笔记", id.as_str()))?;
        note.apply_update(update, now)?;
        ensure_folder_exists(&tx, note.folder_id.as_ref())?;
        let encrypted_body = encrypt_body(&codec, &note.body)?;
        let updated = tx
            .execute(
                "UPDATE notes SET
                    title = ?2,
                    summary = ?3,
                    body_encrypted = ?4,
                    folder_id = ?5,
                    host_id = ?6,
                    local_path = ?7,
                    is_pinned = ?8,
                    is_favorite = ?9,
                    position = ?10,
                    updated_at_ms = ?11,
                    last_viewed_at_ms = ?12
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    &note.title,
                    &note.summary,
                    encrypted_body,
                    note.folder_id.as_ref().map(NoteFolderId::as_str),
                    &note.host_id,
                    &note.local_path,
                    i64::from(note.is_pinned),
                    i64::from(note.is_favorite),
                    note.position,
                    note.updated_at,
                    note.last_viewed_at,
                ],
            )
            .map_err(note_sql_error)?;
        if updated != 1 {
            return Err(OrbitError::not_found("笔记", id.as_str()));
        }
        replace_note_tags(&tx, &note.id, &note.tags)?;
        tx.commit().map_err(note_sql_error)?;
        Ok(note)
    }

    pub fn mark_note_viewed(&self, id: &NoteId, now: i64) -> Result<Note, OrbitError> {
        if now <= 0 {
            return Err(OrbitError::invalid_argument("浏览时间必须为正数"));
        }
        self.require_note_access()?;
        let codec = self.note_codec();
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(note_sql_error)?;
        let mut note = get_note_from_connection(&tx, id, &codec)?
            .ok_or_else(|| OrbitError::not_found("笔记", id.as_str()))?;
        note.mark_viewed(now)?;
        let updated = tx
            .execute(
                "UPDATE notes SET last_viewed_at_ms = ?2 WHERE id = ?1",
                params![id.as_str(), now],
            )
            .map_err(note_sql_error)?;
        if updated != 1 {
            return Err(OrbitError::not_found("笔记", id.as_str()));
        }
        tx.commit().map_err(note_sql_error)?;
        Ok(note)
    }

    pub fn delete_note(&self, id: &NoteId) -> Result<bool, OrbitError> {
        self.require_note_access()?;
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(note_sql_error)?;
        let deleted = tx
            .execute("DELETE FROM notes WHERE id = ?1", params![id.as_str()])
            .map_err(note_sql_error)?;
        tx.commit().map_err(note_sql_error)?;
        Ok(deleted == 1)
    }

    pub fn list_note_folders(&self) -> Result<Vec<NoteFolder>, OrbitError> {
        self.require_note_access()?;
        let storage = self.note_storage()?;
        list_folder_rows(&storage.conn)
    }

    pub fn get_note_folder(&self, id: &NoteFolderId) -> Result<Option<NoteFolder>, OrbitError> {
        self.require_note_access()?;
        let storage = self.note_storage()?;
        get_note_folder_from_connection(&storage.conn, id)
    }

    pub fn create_note_folder(
        &self,
        name: &str,
        parent_id: Option<NoteFolderId>,
        position: i64,
        now: i64,
    ) -> Result<NoteFolder, OrbitError> {
        self.create_note_folder_with_id(NoteFolderId::generate(), name, parent_id, position, now)
    }

    pub fn create_note_folder_with_id(
        &self,
        id: NoteFolderId,
        name: &str,
        parent_id: Option<NoteFolderId>,
        position: i64,
        now: i64,
    ) -> Result<NoteFolder, OrbitError> {
        self.require_note_access()?;
        let folder = NoteFolder::create(id, name, parent_id, position, now)?;
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(note_sql_error)?;
        check_folder_id_available(&tx, &folder.id)?;
        ensure_folder_exists(&tx, folder.parent_id.as_ref())?;
        ensure_folder_name_available(&tx, &folder.name, folder.parent_id.as_ref(), None)?;
        tx.execute(
            "INSERT INTO note_folders(
                id, name, parent_id, position, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                folder.id.as_str(),
                &folder.name,
                folder.parent_id.as_ref().map(NoteFolderId::as_str),
                folder.position,
                folder.created_at,
                folder.updated_at,
            ],
        )
        .map_err(note_sql_error)?;
        tx.commit().map_err(note_sql_error)?;
        Ok(folder)
    }

    pub fn update_note_folder(
        &self,
        id: &NoteFolderId,
        name: Option<&str>,
        parent_id: Option<Option<NoteFolderId>>,
        position: Option<i64>,
        now: i64,
    ) -> Result<NoteFolder, OrbitError> {
        self.require_note_access()?;
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(note_sql_error)?;
        let mut folder = get_note_folder_from_connection(&tx, id)?
            .ok_or_else(|| OrbitError::not_found("笔记文件夹", id.as_str()))?;
        folder.apply_update(name, parent_id, position, now)?;
        if let Some(parent_id) = folder.parent_id.as_ref() {
            ensure_folder_exists(&tx, Some(parent_id))?;
            ensure_folder_acyclic(&tx, &folder.id, parent_id)?;
        }
        ensure_folder_name_available(
            &tx,
            &folder.name,
            folder.parent_id.as_ref(),
            Some(&folder.id),
        )?;
        let updated = tx
            .execute(
                "UPDATE note_folders SET
                    name = ?2,
                    parent_id = ?3,
                    position = ?4,
                    updated_at_ms = ?5
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    &folder.name,
                    folder.parent_id.as_ref().map(NoteFolderId::as_str),
                    folder.position,
                    folder.updated_at,
                ],
            )
            .map_err(note_sql_error)?;
        if updated != 1 {
            return Err(OrbitError::not_found("笔记文件夹", id.as_str()));
        }
        tx.commit().map_err(note_sql_error)?;
        Ok(folder)
    }

    pub fn delete_note_folder(&self, id: &NoteFolderId, now: i64) -> Result<bool, OrbitError> {
        Ok(self
            .delete_note_folder_with_summary(id, now)?
            .deleted_folders
            > 0)
    }

    pub fn delete_note_folder_with_summary(
        &self,
        id: &NoteFolderId,
        now: i64,
    ) -> Result<NoteFolderDeleteSummary, OrbitError> {
        self.require_note_access()?;
        if now <= 0 {
            return Err(OrbitError::invalid_argument("文件夹删除时间必须为正数"));
        }
        let mut storage = self.note_storage()?;
        let tx = storage
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(note_sql_error)?;
        let unfiled_notes = tx
            .execute(
                "WITH RECURSIVE subtree(id) AS (
                SELECT id FROM note_folders WHERE id = ?1
                UNION
                SELECT folder.id
                FROM note_folders AS folder
                JOIN subtree ON folder.parent_id = subtree.id
             )
             UPDATE notes
             SET folder_id = NULL, updated_at_ms = ?2
             WHERE folder_id IN (SELECT id FROM subtree)",
                params![id.as_str(), now],
            )
            .map_err(note_sql_error)?;
        let deleted = tx
            .execute(
                "WITH RECURSIVE subtree(id) AS (
                    SELECT id FROM note_folders WHERE id = ?1
                    UNION
                    SELECT folder.id
                    FROM note_folders AS folder
                    JOIN subtree ON folder.parent_id = subtree.id
                 )
                 DELETE FROM note_folders WHERE id IN (SELECT id FROM subtree)",
                params![id.as_str()],
            )
            .map_err(note_sql_error)?;
        tx.commit().map_err(note_sql_error)?;
        Ok(NoteFolderDeleteSummary {
            deleted_folders: deleted,
            unfiled_notes,
        })
    }
}

struct NoteRow {
    id: String,
    title: String,
    summary: String,
    body_encrypted: String,
    folder_id: Option<String>,
    host_id: String,
    local_path: String,
    is_pinned: i64,
    is_favorite: i64,
    position: i64,
    created_at: i64,
    updated_at: i64,
    last_viewed_at: Option<i64>,
}

fn map_note_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<NoteRow> {
    Ok(NoteRow {
        id: row.get(0)?,
        title: row.get(1)?,
        summary: row.get(2)?,
        body_encrypted: row.get(3)?,
        folder_id: row.get(4)?,
        host_id: row.get(5)?,
        local_path: row.get(6)?,
        is_pinned: row.get(7)?,
        is_favorite: row.get(8)?,
        position: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        last_viewed_at: row.get(12)?,
    })
}

fn map_folder_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, String, Option<String>, i64, i64, i64)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn decode_note_row(
    row: &NoteRow,
    codec: &SecretCodec,
    connection: &Connection,
) -> Result<Note, OrbitError> {
    let id = NoteId::parse(row.id.clone())
        .map_err(|_| note_internal("NOTE_CORRUPT_ID", "stored note id is invalid"))?;
    let folder_id = row
        .folder_id
        .as_deref()
        .map(NoteFolderId::parse)
        .transpose()
        .map_err(|_| note_internal("NOTE_CORRUPT_FOLDER", "stored note folder id is invalid"))?;
    let tags = load_note_tags(connection, &id)?;
    let body = decrypt_body(codec, &row.body_encrypted)?;
    Ok(Note {
        id,
        title: row.title.clone(),
        summary: row.summary.clone(),
        body,
        folder_id,
        host_id: row.host_id.clone(),
        local_path: row.local_path.clone(),
        tags,
        is_pinned: row.is_pinned != 0,
        is_favorite: row.is_favorite != 0,
        position: row.position,
        created_at: row.created_at,
        updated_at: row.updated_at,
        last_viewed_at: row.last_viewed_at.filter(|value| *value > 0),
    })
}

fn decode_folder_row(
    row: (String, String, Option<String>, i64, i64, i64),
) -> Result<NoteFolder, OrbitError> {
    let id = NoteFolderId::parse(row.0)
        .map_err(|_| note_internal("NOTE_FOLDER_CORRUPT_ID", "stored folder id is invalid"))?;
    let parent_id =
        row.2.map(NoteFolderId::parse).transpose().map_err(|_| {
            note_internal("NOTE_FOLDER_CORRUPT_PARENT", "stored parent id is invalid")
        })?;
    Ok(NoteFolder {
        id,
        name: row.1,
        parent_id,
        position: row.3,
        created_at: row.4,
        updated_at: row.5,
    })
}

fn get_note_from_connection(
    connection: &Connection,
    id: &NoteId,
    codec: &SecretCodec,
) -> Result<Option<Note>, OrbitError> {
    let row = connection
        .query_row(
            &format!("SELECT {NOTE_COLUMNS} FROM notes WHERE id = ?1"),
            params![id.as_str()],
            map_note_row,
        )
        .optional()
        .map_err(note_sql_error)?;
    row.as_ref()
        .map(|row| decode_note_row(row, codec, connection))
        .transpose()
}

fn list_folder_rows(connection: &Connection) -> Result<Vec<NoteFolder>, OrbitError> {
    let mut statement = connection
        .prepare(
            "SELECT id, name, parent_id, position, created_at_ms, updated_at_ms
             FROM note_folders
             ORDER BY position ASC, name COLLATE NOCASE ASC, id ASC",
        )
        .map_err(note_sql_error)?;
    let rows = statement
        .query_map([], map_folder_row)
        .map_err(note_sql_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(note_sql_error)?;
    rows.into_iter().map(decode_folder_row).collect()
}

fn get_note_folder_from_connection(
    connection: &Connection,
    id: &NoteFolderId,
) -> Result<Option<NoteFolder>, OrbitError> {
    let row = connection
        .query_row(
            "SELECT id, name, parent_id, position, created_at_ms, updated_at_ms
             FROM note_folders WHERE id = ?1",
            params![id.as_str()],
            map_folder_row,
        )
        .optional()
        .map_err(note_sql_error)?;
    row.map(decode_folder_row).transpose()
}

fn ensure_folder_exists(
    connection: &Connection,
    folder_id: Option<&NoteFolderId>,
) -> Result<(), OrbitError> {
    let Some(folder_id) = folder_id else {
        return Ok(());
    };
    let exists = connection
        .query_row(
            "SELECT 1 FROM note_folders WHERE id = ?1",
            params![folder_id.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(note_sql_error)?
        .is_some();
    if !exists {
        return Err(OrbitError::not_found("笔记文件夹", folder_id.as_str()));
    }
    Ok(())
}

fn check_note_id_available(connection: &Connection, id: &NoteId) -> Result<(), OrbitError> {
    let exists = connection
        .query_row(
            "SELECT 1 FROM notes WHERE id = ?1",
            params![id.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(note_sql_error)?
        .is_some();
    if exists {
        return Err(OrbitError::conflict(format!(
            "笔记标识已存在: {}",
            id.as_str()
        )));
    }
    Ok(())
}

fn check_folder_id_available(connection: &Connection, id: &NoteFolderId) -> Result<(), OrbitError> {
    let exists = connection
        .query_row(
            "SELECT 1 FROM note_folders WHERE id = ?1",
            params![id.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(note_sql_error)?
        .is_some();
    if exists {
        return Err(OrbitError::conflict(format!(
            "笔记文件夹标识已存在: {}",
            id.as_str()
        )));
    }
    Ok(())
}

fn ensure_folder_name_available(
    connection: &Connection,
    name: &str,
    parent_id: Option<&NoteFolderId>,
    excluding: Option<&NoteFolderId>,
) -> Result<(), OrbitError> {
    let duplicate = connection
        .query_row(
            "SELECT 1 FROM note_folders
             WHERE name = ?1 COLLATE NOCASE
               AND COALESCE(parent_id, '') = ?2
               AND (?3 IS NULL OR id != ?3)
             LIMIT 1",
            params![
                name,
                parent_id.map(NoteFolderId::as_str).unwrap_or(""),
                excluding.map(NoteFolderId::as_str),
            ],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(note_sql_error)?
        .is_some();
    if duplicate {
        return Err(OrbitError::conflict("同一目录下已存在同名笔记文件夹"));
    }
    Ok(())
}

fn ensure_folder_acyclic(
    connection: &Connection,
    folder_id: &NoteFolderId,
    parent_id: &NoteFolderId,
) -> Result<(), OrbitError> {
    let creates_cycle = connection
        .query_row(
            "WITH RECURSIVE descendants(id) AS (
                SELECT id FROM note_folders WHERE parent_id = ?1
                UNION
                SELECT folder.id
                FROM note_folders AS folder
                JOIN descendants ON folder.parent_id = descendants.id
             )
             SELECT EXISTS(SELECT 1 FROM descendants WHERE id = ?2)",
            params![folder_id.as_str(), parent_id.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .map_err(note_sql_error)?
        != 0;
    if creates_cycle || folder_id == parent_id {
        return Err(OrbitError::invalid_argument("笔记文件夹层级不能形成循环"));
    }
    Ok(())
}

fn replace_note_tags(
    connection: &Connection,
    note_id: &NoteId,
    tags: &[String],
) -> Result<(), OrbitError> {
    connection
        .execute(
            "DELETE FROM note_tags WHERE note_id = ?1",
            params![note_id.as_str()],
        )
        .map_err(note_sql_error)?;
    let mut statement = connection
        .prepare("INSERT INTO note_tags(note_id, tag) VALUES (?1, ?2)")
        .map_err(note_sql_error)?;
    for tag in normalize_tags(tags)? {
        statement
            .execute(params![note_id.as_str(), tag])
            .map_err(note_sql_error)?;
    }
    Ok(())
}

fn load_note_tags(connection: &Connection, note_id: &NoteId) -> Result<Vec<String>, OrbitError> {
    let mut statement = connection
        .prepare(
            "SELECT tag FROM note_tags
             WHERE note_id = ?1
             ORDER BY rowid ASC",
        )
        .map_err(note_sql_error)?;
    let tags = statement
        .query_map(params![note_id.as_str()], |row| row.get::<_, String>(0))
        .map_err(note_sql_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(note_sql_error)?;
    Ok(tags)
}

fn encrypt_body(codec: &SecretCodec, body: &SecretString) -> Result<String, OrbitError> {
    codec.encrypt(body.expose()).map_err(note_vault_error)
}

fn decrypt_body(codec: &SecretCodec, encrypted: &str) -> Result<SecretString, OrbitError> {
    codec
        .decrypt(encrypted)
        .map(SecretString::from)
        .map_err(note_vault_error)
}

fn note_vault_error(error: VaultError) -> OrbitError {
    OrbitError::new(
        ErrorCode::Internal,
        format!("NOTE_ENCRYPTION: {}", error.code()),
        false,
    )
}

fn note_sql_error(error: rusqlite::Error) -> OrbitError {
    OrbitError::new(ErrorCode::Internal, format!("NOTE_SQLITE: {error}"), true)
}

fn note_internal(code: &str, message: &str) -> OrbitError {
    OrbitError::new(ErrorCode::Internal, format!("{code}: {message}"), false)
}

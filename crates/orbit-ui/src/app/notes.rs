//! Native notes workbench: folders, Markdown editing, previews and bindings.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orbit_domain::note::NoteDraft;
use orbit_domain::{
    MachineId, Note, NoteFolder, NoteFolderId, NoteId, NoteInput, NoteQuery, NoteSort, NoteUpdate,
    SecretString, TrashEntry, TrashId, TrashKind,
};

use super::*;

const NOTE_DRAFT_DEBOUNCE_MS: u64 = 900;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NoteFolderFilter {
    All,
    Unfiled,
    Folder(NoteFolderId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NoteHostFilter {
    All,
    Unbound,
    Host(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoteExportScope {
    Current,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoteTransferAction {
    ExportMarkdown,
    ExportJson,
    ImportMarkdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoteDraftStatus {
    Clean,
    Dirty,
    Saved,
    Recovered,
}

impl NoteDraftStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Clean => "已同步",
            Self::Dirty => "有未保存更改",
            Self::Saved => "草稿已加密保存",
            Self::Recovered => "已恢复未保存草稿",
        }
    }
}

pub(super) struct NotesWorkbench {
    pub(super) preview: bool,
    pub(super) folders: Vec<NoteFolder>,
    pub(super) notes: Vec<Note>,
    pub(super) selected_note: Option<NoteId>,
    pub(super) folder_filter: NoteFolderFilter,
    pub(super) tag_filter: Option<String>,
    pub(super) host_filter: NoteHostFilter,
    pub(super) sort: NoteSort,
    pub(super) favorite_only: bool,
    pub(super) show_preview: bool,
    pub(super) search_input: Option<Entity<InputState>>,
    pub(super) search_subscription: Option<Subscription>,
    pub(super) title_input: Option<Entity<InputState>>,
    pub(super) body_input: Option<Entity<TextareaState>>,
    pub(super) tags_input: Option<Entity<InputState>>,
    pub(super) host_input: Option<Entity<InputState>>,
    pub(super) path_input: Option<Entity<InputState>>,
    pub(super) folder_input: Option<Entity<InputState>>,
    pub(super) folder_rename_input: Option<Entity<InputState>>,
    pub(super) transfer_path_input: Option<Entity<InputState>>,
    pub(super) folder_rename_id: Option<NoteFolderId>,
    pub(super) folder_delete_confirm: Option<NoteFolderId>,
    pub(super) export_scope: NoteExportScope,
    pub(super) transfer_open: bool,
    pub(super) drafts: HashMap<String, NoteDraft>,
    pub(super) draft_key: Option<String>,
    pub(super) note_dirty: bool,
    pub(super) draft_status: NoteDraftStatus,
    draft_generation: u64,
    persisted_generation: u64,
    restoring_inputs: bool,
    new_draft_counter: u64,
    _editor_subscriptions: Vec<Subscription>,
    pub(super) draft_note_id: Option<NoteId>,
    pub(super) notice: Option<String>,
    pub(super) error: Option<String>,
}

struct NoteEditorValues<'a> {
    title: &'a str,
    body: &'a str,
    tags: &'a str,
    host_id: &'a str,
    local_path: &'a str,
}

impl NotesWorkbench {
    pub(super) fn empty(preview: bool) -> Self {
        Self {
            preview,
            folders: Vec::new(),
            notes: Vec::new(),
            selected_note: None,
            folder_filter: NoteFolderFilter::All,
            tag_filter: None,
            host_filter: NoteHostFilter::All,
            sort: NoteSort::Recent,
            favorite_only: false,
            show_preview: false,
            search_input: None,
            search_subscription: None,
            title_input: None,
            body_input: None,
            tags_input: None,
            host_input: None,
            path_input: None,
            folder_input: None,
            folder_rename_input: None,
            transfer_path_input: None,
            folder_rename_id: None,
            folder_delete_confirm: None,
            export_scope: NoteExportScope::Current,
            transfer_open: false,
            drafts: HashMap::new(),
            draft_key: None,
            note_dirty: false,
            draft_status: NoteDraftStatus::Clean,
            draft_generation: 0,
            persisted_generation: 0,
            restoring_inputs: false,
            new_draft_counter: 0,
            _editor_subscriptions: Vec::new(),
            draft_note_id: None,
            notice: None,
            error: None,
        }
    }

    pub(super) fn preview() -> Self {
        let now = preview_now_ms();
        let root = NoteFolder::create(
            NoteFolderId::parse("preview-folder-runbooks").expect("folder id"),
            "Runbooks",
            None,
            0,
            now,
        )
        .expect("folder");
        let child = NoteFolder::create(
            NoteFolderId::parse("preview-folder-linux").expect("folder id"),
            "Linux",
            Some(root.id.clone()),
            0,
            now,
        )
        .expect("folder");
        let first = Note::create(
            NoteId::parse("preview-note-database").expect("note id"),
            NoteInput {
                title: "数据库巡检".to_owned(),
                body: SecretString::from(
                    "# 数据库巡检\n\n- 检查复制延迟\n- 查看慢查询\n\n```sql\nSELECT now();\n```\n\n绑定节点 `edge-gateway-01`，用于交接班前快速确认。",
                ),
                folder_id: Some(child.id.clone()),
                host_id: "edge-gateway-01".to_owned(),
                local_path: "~/notes/database.md".to_owned(),
                tags: vec!["prod".to_owned(), "db".to_owned()],
                is_pinned: true,
                is_favorite: true,
                position: 0,
            },
            now - 120_000,
        )
        .expect("preview note");
        let second = Note::create(
            NoteId::parse("preview-note-network").expect("note id"),
            NoteInput {
                title: "网络排障".to_owned(),
                body: SecretString::from(
                    "# 网络排障\n\n1. 确认 DNS 解析\n2. 检查路由与防火墙\n3. 附上 `ip route` 输出",
                ),
                folder_id: Some(root.id.clone()),
                tags: vec!["oncall".to_owned()],
                position: 1,
                ..NoteInput::default()
            },
            now - 60_000,
        )
        .expect("preview note");
        let third = Note::create(
            NoteId::parse("preview-note-inbox").expect("note id"),
            NoteInput {
                title: "待整理".to_owned(),
                body: SecretString::from("把本周的故障复盘整理成可执行清单。"),
                tags: vec!["inbox".to_owned()],
                position: 2,
                ..NoteInput::default()
            },
            now,
        )
        .expect("preview note");
        let mut workbench = Self::empty(true);
        workbench.folders = vec![root, child];
        workbench.notes = vec![first.clone(), second, third];
        workbench.selected_note = Some(first.id.clone());
        workbench.notice = Some("预览模式：笔记仅保存在当前进程。".to_owned());
        workbench
    }

    pub(super) fn from_runtime(runtime: &NativeRuntime) -> Self {
        let mut workbench = Self::empty(false);
        workbench.reload(runtime);
        workbench.reload_drafts(runtime);
        workbench
    }

    pub(super) fn reload(&mut self, runtime: &NativeRuntime) {
        match runtime.list_note_folders_blocking() {
            Ok(folders) => self.folders = folders,
            Err(error) => {
                self.error = Some(format!("读取笔记文件夹失败 ({}): {error}", error.code()))
            }
        }
        match runtime.list_notes_blocking(&NoteQuery::default()) {
            Ok(notes) => {
                self.notes = notes;
                if self
                    .selected_note
                    .as_ref()
                    .is_some_and(|id| !self.notes.iter().any(|note| &note.id == id))
                {
                    self.selected_note = None;
                }
                if self.selected_note.is_none() && self.draft_key.is_none() {
                    self.selected_note = self.notes.first().map(|note| note.id.clone());
                }
            }
            Err(error) => self.error = Some(format!("读取笔记失败 ({}): {error}", error.code())),
        }
    }

    pub(super) fn reload_drafts(&mut self, runtime: &NativeRuntime) {
        match runtime.list_note_drafts_blocking() {
            Ok(drafts) => {
                self.drafts = drafts
                    .into_iter()
                    .map(|draft| (draft.draft_id.clone(), draft))
                    .collect();
            }
            Err(error) => {
                self.error = Some(format!("读取未保存草稿失败 ({}): {error}", error.code()));
            }
        }
    }

    fn selected_note(&self) -> Option<&Note> {
        self.selected_note
            .as_ref()
            .and_then(|id| self.notes.iter().find(|note| &note.id == id))
    }

    fn visible_notes(&self, query: &str) -> Vec<Note> {
        let query = query.trim().to_lowercase();
        let mut notes = self
            .notes
            .iter()
            .filter(|note| match &self.folder_filter {
                NoteFolderFilter::All => true,
                NoteFolderFilter::Unfiled => note.folder_id.is_none(),
                NoteFolderFilter::Folder(id) => note.folder_id.as_ref() == Some(id),
            })
            .filter(|note| !self.favorite_only || note.is_favorite)
            .filter(|note| {
                self.tag_filter.as_deref().is_none_or(|filter| {
                    note.tags.iter().any(|tag| tag.eq_ignore_ascii_case(filter))
                })
            })
            .filter(|note| match &self.host_filter {
                NoteHostFilter::All => true,
                NoteHostFilter::Unbound => note.host_id.trim().is_empty(),
                NoteHostFilter::Host(host_id) => note.host_id.eq_ignore_ascii_case(host_id),
            })
            .filter(|note| query.is_empty() || note.matches_search(&query))
            .cloned()
            .collect::<Vec<_>>();
        notes.sort_by(|left, right| {
            match self.sort {
                NoteSort::Recent => right
                    .last_viewed_at
                    .unwrap_or(right.updated_at)
                    .cmp(&left.last_viewed_at.unwrap_or(left.updated_at))
                    .then_with(|| right.updated_at.cmp(&left.updated_at)),
                NoteSort::Favorite => right
                    .is_favorite
                    .cmp(&left.is_favorite)
                    .then_with(|| right.updated_at.cmp(&left.updated_at)),
                NoteSort::Updated => right.updated_at.cmp(&left.updated_at),
                NoteSort::Created => right.created_at.cmp(&left.created_at),
                NoteSort::Title => left.title.to_lowercase().cmp(&right.title.to_lowercase()),
            }
            .then_with(|| left.id.as_str().cmp(right.id.as_str()))
        });
        notes
    }

    fn filter_summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(tag) = &self.tag_filter {
            parts.push(format!("标签: {tag}"));
        }
        match &self.host_filter {
            NoteHostFilter::All => {}
            NoteHostFilter::Unbound => parts.push("主机: 未绑定".to_owned()),
            NoteHostFilter::Host(host_id) => parts.push(format!("主机: {host_id}")),
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    fn note_filter_options(&self) -> (Vec<String>, Vec<String>) {
        let mut tags = self
            .notes
            .iter()
            .flat_map(|note| note.tags.iter().cloned())
            .collect::<Vec<_>>();
        tags.sort_by_key(|tag| tag.to_lowercase());
        tags.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
        if let Some(active) = &self.tag_filter
            && !tags.iter().any(|tag| tag.eq_ignore_ascii_case(active))
        {
            tags.insert(0, active.clone());
        }

        let mut hosts = self
            .notes
            .iter()
            .map(|note| note.host_id.trim())
            .filter(|host| !host.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        hosts.sort_by_key(|host| host.to_lowercase());
        hosts.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
        if let NoteHostFilter::Host(active) = &self.host_filter
            && !hosts.iter().any(|host| host.eq_ignore_ascii_case(active))
        {
            hosts.insert(0, active.clone());
        }
        (tags, hosts)
    }

    fn visible_new_drafts(&self) -> Vec<NoteDraft> {
        let mut drafts = self
            .drafts
            .values()
            .filter(|draft| draft.note_id.is_none())
            .filter(|draft| self.draft_key.as_deref() != Some(draft.draft_id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        drafts.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.draft_id.cmp(&right.draft_id))
        });
        drafts
    }

    fn latest_new_draft(&self) -> Option<NoteDraft> {
        self.visible_new_drafts().into_iter().next()
    }
}

impl OrbitShell {
    pub(super) fn ensure_notes_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notes.search_input.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("搜索标题、正文或标签…"));
            let subscription = cx.subscribe(&input, |_this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.notes.search_input = Some(input);
            self.notes.search_subscription = Some(subscription);
        }
        if self.notes.title_input.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("笔记标题"));
            let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.on_note_editor_changed(cx);
                }
            });
            self.notes.title_input = Some(input);
            self.notes._editor_subscriptions.push(subscription);
        }
        if self.notes.body_input.is_none() {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder("使用 Markdown 记录命令、上下文与排障步骤…")
                    .rows(14)
            });
            let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.on_note_editor_changed(cx);
                }
            });
            self.notes.body_input = Some(input);
            self.notes._editor_subscriptions.push(subscription);
        }
        if self.notes.tags_input.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("标签，逗号分隔"));
            let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.on_note_editor_changed(cx);
                }
            });
            self.notes.tags_input = Some(input);
            self.notes._editor_subscriptions.push(subscription);
        }
        if self.notes.host_input.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("绑定主机 ID（可选）"));
            let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.on_note_editor_changed(cx);
                }
            });
            self.notes.host_input = Some(input);
            self.notes._editor_subscriptions.push(subscription);
        }
        if self.notes.path_input.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("本地文件路径（可选）"));
            let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.on_note_editor_changed(cx);
                }
            });
            self.notes.path_input = Some(input);
            self.notes._editor_subscriptions.push(subscription);
        }
        if self.notes.folder_input.is_none() {
            self.notes.folder_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("新文件夹名称")));
        }
        if self.notes.folder_rename_input.is_none() {
            self.notes.folder_rename_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("文件夹名称")));
        }
        if self.notes.transfer_path_input.is_none() {
            self.notes.transfer_path_input = Some(cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("导入文件或导出目标的完整本地路径（例如 /Users/me/notes.json）")
            }));
        }
        if self.notes.draft_key.is_none() {
            self.initialize_note_editor(window, cx);
        }
    }

    fn initialize_note_editor(&mut self, window: &mut Window, cx: &mut App) {
        let selected_id = self.notes.selected_note.clone();
        let selected_draft = selected_id
            .as_ref()
            .and_then(|id| self.notes.drafts.get(id.as_str()).cloned());
        let new_draft = self.notes.latest_new_draft();
        let recover_new = match (&new_draft, &selected_draft) {
            (Some(new), Some(existing)) => new.updated_at >= existing.updated_at,
            (Some(_), None) => true,
            _ => false,
        };
        if recover_new && let Some(draft) = new_draft {
            let note_id = draft
                .note_id
                .as_deref()
                .and_then(|id| NoteId::parse(id).ok());
            let note_exists = note_id
                .as_ref()
                .is_some_and(|id| self.notes.notes.iter().any(|note| &note.id == id));
            self.notes.selected_note = note_exists.then_some(note_id).flatten();
            self.apply_note_draft_to_inputs(&draft, window, cx);
            self.notes.notice = Some("已恢复未保存的加密草稿".to_owned());
            return;
        }
        if let Some(draft) = selected_draft {
            self.apply_note_draft_to_inputs(&draft, window, cx);
            self.notes.notice = Some("已恢复未保存的加密草稿".to_owned());
        } else if let Some(note) = self.notes.selected_note().cloned() {
            self.sync_note_draft(&note, window, cx);
        } else {
            self.begin_blank_new_draft(window, cx);
        }
    }

    fn sync_note_draft(&mut self, note: &Note, window: &mut Window, cx: &mut App) {
        let tags = note.tags.join(", ");
        self.set_note_input_values(
            NoteEditorValues {
                title: &note.title,
                body: note.body.expose(),
                tags: &tags,
                host_id: &note.host_id,
                local_path: &note.local_path,
            },
            window,
            cx,
        );
        self.notes.draft_key = Some(note.id.as_str().to_owned());
        self.notes.draft_note_id = Some(note.id.clone());
        self.notes.note_dirty = false;
        self.notes.draft_status = NoteDraftStatus::Clean;
        self.notes.draft_generation = self.notes.draft_generation.wrapping_add(1);
        self.notes.persisted_generation = self.notes.draft_generation;
    }

    fn apply_note_draft_to_inputs(&mut self, draft: &NoteDraft, window: &mut Window, cx: &mut App) {
        let tags = draft.tags.join(", ");
        self.set_note_input_values(
            NoteEditorValues {
                title: &draft.title,
                body: draft.body.expose(),
                tags: &tags,
                host_id: &draft.host_id,
                local_path: &draft.local_path,
            },
            window,
            cx,
        );
        self.notes.draft_key = Some(draft.draft_id.clone());
        self.notes.draft_note_id = draft
            .note_id
            .as_deref()
            .and_then(|id| NoteId::parse(id).ok());
        self.notes.note_dirty = true;
        self.notes.draft_status = NoteDraftStatus::Recovered;
        self.notes.draft_generation = self.notes.draft_generation.wrapping_add(1);
        self.notes.persisted_generation = self.notes.draft_generation;
    }

    fn set_note_input_values(
        &mut self,
        values: NoteEditorValues<'_>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.notes.restoring_inputs = true;
        if let Some(input) = &self.notes.title_input {
            input.update(cx, |state, cx| {
                state.set_value(values.title.to_owned(), window, cx);
            });
        }
        if let Some(input) = &self.notes.body_input {
            input.update(cx, |state, cx| {
                state.set_value(values.body.to_owned(), window, cx);
            });
        }
        if let Some(input) = &self.notes.tags_input {
            input.update(cx, |state, cx| {
                state.set_value(values.tags.to_owned(), window, cx);
            });
        }
        if let Some(input) = &self.notes.host_input {
            input.update(cx, |state, cx| {
                state.set_value(values.host_id.to_owned(), window, cx);
            });
        }
        if let Some(input) = &self.notes.path_input {
            input.update(cx, |state, cx| {
                state.set_value(values.local_path.to_owned(), window, cx);
            });
        }
        self.notes.restoring_inputs = false;
    }

    fn clear_note_draft(&mut self, window: &mut Window, cx: &mut App) {
        self.set_note_input_values(
            NoteEditorValues {
                title: "",
                body: "",
                tags: "",
                host_id: "",
                local_path: "",
            },
            window,
            cx,
        );
    }

    fn begin_blank_new_draft(&mut self, window: &mut Window, cx: &mut App) {
        self.notes.new_draft_counter = self.notes.new_draft_counter.wrapping_add(1);
        self.notes.draft_key = Some(format!(
            "new-note-{}-{}",
            preview_now_ms(),
            self.notes.new_draft_counter
        ));
        self.notes.draft_note_id = None;
        self.clear_note_draft(window, cx);
        self.notes.note_dirty = false;
        self.notes.draft_status = NoteDraftStatus::Clean;
        self.notes.draft_generation = self.notes.draft_generation.wrapping_add(1);
        self.notes.persisted_generation = self.notes.draft_generation;
    }

    fn note_input_value(input: Option<&Entity<InputState>>, cx: &App) -> String {
        input
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default()
    }

    fn current_note_draft(&self, cx: &App) -> Option<NoteDraft> {
        let draft_id = self.notes.draft_key.clone()?;
        let previous_folder = self
            .notes
            .drafts
            .get(&draft_id)
            .and_then(|draft| draft.folder_id.clone());
        let selected_folder = self
            .notes
            .draft_note_id
            .as_ref()
            .and_then(|id| self.notes.notes.iter().find(|note| &note.id == id))
            .and_then(|note| note.folder_id.as_ref().map(|id| id.as_str().to_owned()));
        let filter_folder = match &self.notes.folder_filter {
            NoteFolderFilter::Folder(id) => Some(id.as_str().to_owned()),
            _ => None,
        };
        let tags = Self::note_input_value(self.notes.tags_input.as_ref(), cx)
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        Some(NoteDraft {
            draft_id,
            note_id: self
                .notes
                .draft_note_id
                .as_ref()
                .map(NoteId::as_str)
                .map(str::to_owned),
            title: Self::note_input_value(self.notes.title_input.as_ref(), cx),
            body: SecretString::from(self.note_body_value(cx)),
            folder_id: previous_folder.or(selected_folder).or(filter_folder),
            host_id: Self::note_input_value(self.notes.host_input.as_ref(), cx),
            local_path: Self::note_input_value(self.notes.path_input.as_ref(), cx),
            tags,
            updated_at: preview_now_ms(),
        })
    }

    fn persist_current_note_draft(&mut self, cx: &mut App) {
        let Some(draft) = self.current_note_draft(cx) else {
            return;
        };
        if let Err(error) = draft.validate() {
            self.notes.error = Some(format!("草稿保存失败: {error}"));
            self.notes.draft_status = NoteDraftStatus::Dirty;
            return;
        }
        let draft_id = draft.draft_id.clone();
        let generation = self.notes.draft_generation;
        if draft.is_blank_new() {
            self.notes.drafts.remove(&draft_id);
            if !self.notes.preview
                && let Some(runtime) = self.open_runtime()
                && let Err(error) = runtime.delete_note_draft_blocking(&draft_id)
            {
                self.notes.error = Some(format!("清理空草稿失败: {error}"));
                return;
            }
            self.notes.persisted_generation = generation;
            self.notes.draft_status = NoteDraftStatus::Clean;
            return;
        }
        if self.notes.preview {
            self.notes.drafts.insert(draft_id, draft);
            self.notes.persisted_generation = generation;
            self.notes.draft_status = NoteDraftStatus::Saved;
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.notes.draft_status = NoteDraftStatus::Dirty;
            return;
        };
        match runtime.save_note_draft_blocking(&draft) {
            Ok(()) => {
                self.notes.drafts.insert(draft_id, draft);
                self.notes.persisted_generation = generation;
                self.notes.draft_status = NoteDraftStatus::Saved;
                self.notes.error = None;
            }
            Err(error) => {
                self.notes.error = Some(format!("草稿保存失败: {error}"));
                self.notes.draft_status = NoteDraftStatus::Dirty;
            }
        }
    }

    fn commit_current_note_draft(&mut self, cx: &mut App) {
        if self.notes.note_dirty && self.notes.draft_generation != self.notes.persisted_generation {
            self.persist_current_note_draft(cx);
        }
    }

    fn on_note_editor_changed(&mut self, cx: &mut Context<Self>) {
        if self.notes.restoring_inputs {
            return;
        }
        self.notes.note_dirty = true;
        self.notes.draft_status = NoteDraftStatus::Dirty;
        self.notes.draft_generation = self.notes.draft_generation.wrapping_add(1);
        let generation = self.notes.draft_generation;
        if matches!(self.binding, RuntimeBinding::Open { .. }) {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(NOTE_DRAFT_DEBOUNCE_MS))
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    if shell.notes.note_dirty && shell.notes.draft_generation == generation {
                        shell.commit_current_note_draft(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn note_body_value(&self, cx: &App) -> String {
        self.notes
            .body_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default()
    }

    pub(super) fn refresh_notes(&mut self, cx: &mut Context<Self>) {
        if self.notes.title_input.is_some() {
            self.commit_current_note_draft(cx);
        }
        if let RuntimeBinding::Open { runtime } = self.binding.clone() {
            self.notes.reload(&runtime);
            self.notes.reload_drafts(&runtime);
            if self.notes.draft_key.is_some()
                && self.notes.selected_note.is_none()
                && self.notes.draft_note_id.is_some()
            {
                self.notes.draft_key = None;
            }
        }
        cx.notify();
    }

    fn show_note_editor(&mut self, note: &Note, window: &mut Window, cx: &mut App) {
        if let Some(draft) = self.notes.drafts.get(note.id.as_str()).cloned() {
            self.apply_note_draft_to_inputs(&draft, window, cx);
            self.notes.notice = Some("已恢复未保存的加密草稿".to_owned());
        } else {
            self.sync_note_draft(note, window, cx);
        }
    }

    pub(super) fn select_note(&mut self, id: NoteId, window: &mut Window, cx: &mut Context<Self>) {
        if self.notes.selected_note.as_ref() == Some(&id)
            && self.notes.draft_key.as_deref() == Some(id.as_str())
        {
            self.notes.show_preview = false;
            self.notes.error = None;
            cx.notify();
            return;
        }
        self.commit_current_note_draft(cx);
        self.notes.selected_note = Some(id.clone());
        if let Some(mut note) = self.notes.notes.iter().find(|note| note.id == id).cloned() {
            let _ = note.mark_viewed(preview_now_ms());
            if let Some(existing) = self.notes.notes.iter_mut().find(|item| item.id == id) {
                existing.last_viewed_at = note.last_viewed_at;
            }
            if matches!(self.binding, RuntimeBinding::Open { .. })
                && let Some(runtime) = self.open_runtime()
            {
                let _ = runtime.mark_note_viewed_blocking(&id);
                self.notes.reload(&runtime);
            }
            self.show_note_editor(&note, window, cx);
        }
        self.notes.show_preview = false;
        self.notes.error = None;
        cx.notify();
    }

    pub(super) fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_current_note_draft(cx);
        self.notes.selected_note = None;
        self.notes.show_preview = false;
        self.notes.error = None;
        self.begin_blank_new_draft(window, cx);
        self.notes.notice = Some("已开始新笔记草稿".to_owned());
        if let Some(input) = &self.notes.title_input {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    fn open_note_draft(&mut self, draft_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.notes.draft_key.as_deref() == Some(draft_id) {
            return;
        }
        self.commit_current_note_draft(cx);
        let Some(draft) = self.notes.drafts.get(draft_id).cloned() else {
            self.notes.error = Some("未找到该草稿".to_owned());
            cx.notify();
            return;
        };
        let note_id = draft
            .note_id
            .as_deref()
            .and_then(|id| NoteId::parse(id).ok());
        self.notes.selected_note =
            note_id.filter(|id| self.notes.notes.iter().any(|note| &note.id == id));
        self.apply_note_draft_to_inputs(&draft, window, cx);
        self.notes.show_preview = false;
        self.notes.error = None;
        self.notes.notice = Some("已恢复未保存的加密草稿".to_owned());
        cx.notify();
    }

    pub(super) fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = Self::note_input_value(self.notes.title_input.as_ref(), cx);
        let body = self.note_body_value(cx);
        let tags = Self::note_input_value(self.notes.tags_input.as_ref(), cx)
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let host_id = Self::note_input_value(self.notes.host_input.as_ref(), cx)
            .trim()
            .to_owned();
        let local_path = Self::note_input_value(self.notes.path_input.as_ref(), cx)
            .trim()
            .to_owned();
        let preview = self.notes.preview;
        let result = if let Some(id) = self.notes.selected_note.clone() {
            let existing = self.notes.notes.iter().find(|note| note.id == id).cloned();
            let update = NoteUpdate {
                title: Some(title),
                body: Some(SecretString::from(body)),
                host_id: Some(host_id),
                local_path: Some(local_path),
                tags: Some(tags),
                ..NoteUpdate::default()
            };
            if preview {
                existing
                    .map(|mut note| {
                        note.apply_update(update, preview_now_ms())?;
                        Ok(note)
                    })
                    .unwrap_or_else(|| {
                        Err(orbit_domain::OrbitError::not_found("笔记", id.as_str()))
                    })
            } else if let Some(runtime) = self.open_runtime() {
                runtime
                    .update_note_blocking(&id, update)
                    .map_err(|error| orbit_domain::OrbitError::internal(error.to_string()))
            } else {
                Err(orbit_domain::OrbitError::workspace_locked())
            }
        } else {
            let folder_id = self
                .notes
                .draft_key
                .as_ref()
                .and_then(|key| self.notes.drafts.get(key))
                .and_then(|draft| draft.folder_id.as_deref())
                .and_then(|id| NoteFolderId::parse(id).ok())
                .or_else(|| match &self.notes.folder_filter {
                    NoteFolderFilter::Folder(id) => Some(id.clone()),
                    _ => None,
                });
            let input = NoteInput {
                title,
                body: SecretString::from(body),
                folder_id,
                host_id,
                local_path,
                tags,
                position: i64::try_from(self.notes.notes.len()).unwrap_or(i64::MAX),
                ..NoteInput::default()
            };
            if preview {
                NoteId::parse(format!("preview-note-{}", self.notes.notes.len() + 1))
                    .and_then(|id| Note::create(id, input, preview_now_ms()))
            } else if let Some(runtime) = self.open_runtime() {
                runtime
                    .create_note_blocking(input)
                    .map_err(|error| orbit_domain::OrbitError::internal(error.to_string()))
            } else {
                Err(orbit_domain::OrbitError::workspace_locked())
            }
        };
        match result {
            Ok(note) => {
                let previous_draft_key = self.notes.draft_key.clone();
                let mut cleanup_error = None;
                if let Some(draft_key) = previous_draft_key {
                    self.notes.drafts.remove(&draft_key);
                    if !preview
                        && let Some(runtime) = self.open_runtime()
                        && let Err(error) = runtime.delete_note_draft_blocking(&draft_key)
                    {
                        cleanup_error = Some(format!("笔记已保存，但清理草稿失败: {error}"));
                    }
                }
                self.notes.error = cleanup_error;
                if preview {
                    if let Some(existing) =
                        self.notes.notes.iter_mut().find(|item| item.id == note.id)
                    {
                        *existing = note.clone();
                    } else {
                        self.notes.notes.push(note.clone());
                    }
                } else if let Some(runtime) = self.open_runtime() {
                    self.notes.reload(&runtime);
                }
                self.notes.selected_note = Some(note.id.clone());
                self.notes.notice = Some(format!("已保存「{}」", note.title));
                self.notes.show_preview = false;
                self.sync_note_draft(&note, window, cx);
                self.model.activity = "笔记已保存".to_owned();
            }
            Err(error) => self.notes.error = Some(format!("保存笔记失败: {error}")),
        }
        cx.notify();
    }

    fn toggle_note_flag(&mut self, id: NoteId, favorite: bool, cx: &mut Context<Self>) {
        let Some(note) = self.notes.notes.iter().find(|note| note.id == id).cloned() else {
            return;
        };
        let value = if favorite {
            !note.is_favorite
        } else {
            !note.is_pinned
        };
        if self.notes.preview {
            if let Some(existing) = self.notes.notes.iter_mut().find(|item| item.id == id) {
                if favorite {
                    existing.is_favorite = value;
                } else {
                    existing.is_pinned = value;
                }
            }
        } else if let Some(runtime) = self.open_runtime() {
            let update = if favorite {
                NoteUpdate {
                    is_favorite: Some(value),
                    ..NoteUpdate::default()
                }
            } else {
                NoteUpdate {
                    is_pinned: Some(value),
                    ..NoteUpdate::default()
                }
            };
            if let Err(error) = runtime.update_note_blocking(&id, update) {
                self.notes.error = Some(format!("更新笔记失败: {error}"));
                cx.notify();
                return;
            }
            self.notes.reload(&runtime);
        }
        self.notes.notice = Some(if favorite {
            if value {
                "已收藏笔记".to_owned()
            } else {
                "已取消收藏".to_owned()
            }
        } else if value {
            "已置顶笔记".to_owned()
        } else {
            "已取消置顶".to_owned()
        });
        cx.notify();
    }

    pub(super) fn delete_selected_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.notes.selected_note().cloned() else {
            return;
        };
        let mut cleanup_error = None;
        if self.notes.preview {
            let relative = format!("notes/{}", note.id.as_str());
            match TrashEntry::new(
                TrashId::generate(),
                TrashKind::Note,
                &relative,
                &relative,
                u64::try_from(note.body.expose().len()).unwrap_or(u64::MAX),
                preview_now_ms(),
                None,
                MachineId::parse(note.host_id.clone()).ok(),
                note.tags.clone(),
                note.title.clone(),
            ) {
                Ok(entry) => {
                    self.notes.notes.retain(|item| item.id != note.id);
                    self.trash.preview_push_note(note.clone(), entry);
                }
                Err(error) => {
                    self.notes.error = Some(format!("删除笔记失败: {error}"));
                    cx.notify();
                    return;
                }
            }
            self.notes.notice = Some(format!("已将「{}」移入回收站", note.title));
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.move_note_to_trash_blocking(&note.id) {
                Ok(_) => self.notes.reload(&runtime),
                Err(error) => {
                    self.notes.error = Some(format!("移入回收站失败: {error}"));
                    cx.notify();
                    return;
                }
            }
            self.notes.notice = Some(format!("已将「{}」移入回收站", note.title));
        }
        let draft_key = self.notes.draft_key.clone();
        if let Some(draft_key) = draft_key {
            self.notes.drafts.remove(&draft_key);
            if !self.notes.preview
                && let Some(runtime) = self.open_runtime()
                && let Err(error) = runtime.delete_note_draft_blocking(&draft_key)
            {
                cleanup_error = Some(format!("清理笔记草稿失败: {error}"));
            }
        }
        self.notes.draft_key = None;
        self.notes.draft_note_id = None;
        self.notes.note_dirty = false;
        self.notes.draft_status = NoteDraftStatus::Clean;
        self.notes.selected_note = self.notes.notes.first().map(|note| note.id.clone());
        if let Some(next) = self.notes.selected_note().cloned() {
            self.show_note_editor(&next, window, cx);
        } else {
            self.begin_blank_new_draft(window, cx);
        }
        self.notes.error = cleanup_error;
        cx.notify();
    }

    pub(super) fn add_note_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = Self::note_input_value(self.notes.folder_input.as_ref(), cx)
            .trim()
            .to_owned();
        if name.is_empty() {
            self.notes.error = Some("文件夹名称不能为空".to_owned());
            cx.notify();
            return;
        }
        let position = i64::try_from(self.notes.folders.len()).unwrap_or(0);
        if self.notes.preview {
            if self
                .notes
                .folders
                .iter()
                .any(|folder| folder.parent_id.is_none() && folder.name.eq_ignore_ascii_case(&name))
            {
                self.notes.error = Some("同一目录下已存在同名笔记文件夹".to_owned());
                cx.notify();
                return;
            }
            self.notes.new_draft_counter = self.notes.new_draft_counter.wrapping_add(1);
            match NoteFolder::create(
                NoteFolderId::parse(format!(
                    "preview-folder-{position}-{}-{}",
                    preview_now_ms(),
                    self.notes.new_draft_counter
                ))
                .expect("folder id"),
                name.clone(),
                None,
                position,
                preview_now_ms(),
            ) {
                Ok(folder) => self.notes.folders.push(folder),
                Err(error) => {
                    self.notes.error = Some(format!("创建文件夹失败: {error}"));
                    cx.notify();
                    return;
                }
            }
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.create_note_folder_blocking(&name, None, position) {
                Ok(_) => self.notes.reload(&runtime),
                Err(error) => {
                    self.notes.error = Some(format!("创建文件夹失败: {error}"));
                    cx.notify();
                    return;
                }
            }
        } else {
            self.notes.error = Some("工作区已锁定，无法创建文件夹".to_owned());
            cx.notify();
            return;
        }
        self.notes.error = None;
        self.notes.notice = Some(format!("已创建文件夹「{name}」"));
        if let Some(input) = &self.notes.folder_input {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    fn begin_note_folder_rename(
        &mut self,
        id: NoteFolderId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.notes.folders.iter().find(|folder| folder.id == id) else {
            self.notes.error = Some("要重命名的文件夹已不存在".to_owned());
            cx.notify();
            return;
        };
        let name = folder.name.clone();
        self.notes.folder_rename_id = Some(id);
        self.notes.folder_delete_confirm = None;
        self.notes.error = None;
        if let Some(input) = &self.notes.folder_rename_input {
            input.update(cx, |state, cx| {
                state.set_value(name, window, cx);
                state.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn cancel_note_folder_rename(&mut self, cx: &mut Context<Self>) {
        self.notes.folder_rename_id = None;
        self.notes.error = None;
        cx.notify();
    }

    fn submit_note_folder_rename(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.notes.folder_rename_id.clone() else {
            return;
        };
        let name = Self::note_input_value(self.notes.folder_rename_input.as_ref(), cx)
            .trim()
            .to_owned();
        if name.is_empty() {
            self.notes.error = Some("文件夹名称不能为空".to_owned());
            cx.notify();
            return;
        }
        if self.notes.preview {
            let Some(index) = self.notes.folders.iter().position(|folder| folder.id == id) else {
                self.notes.error = Some("要重命名的文件夹已不存在".to_owned());
                cx.notify();
                return;
            };
            let mut renamed = self.notes.folders[index].clone();
            if let Err(error) = renamed.apply_update(Some(&name), None, None, preview_now_ms()) {
                self.notes.error = Some(format!("重命名文件夹失败: {error}"));
                cx.notify();
                return;
            }
            if self.notes.folders.iter().any(|folder| {
                folder.id != renamed.id
                    && folder.parent_id == renamed.parent_id
                    && folder.name.eq_ignore_ascii_case(&renamed.name)
            }) {
                self.notes.error = Some("同一目录下已存在同名笔记文件夹".to_owned());
                cx.notify();
                return;
            }
            self.notes.folders[index] = renamed;
        } else if let Some(runtime) = self.open_runtime() {
            if let Err(error) = runtime.update_note_folder_blocking(&id, Some(&name), None, None) {
                self.notes.error = Some(format!("重命名文件夹失败: {error}"));
                cx.notify();
                return;
            }
            self.notes.reload(&runtime);
        } else {
            self.notes.error = Some("工作区已锁定，无法重命名文件夹".to_owned());
            cx.notify();
            return;
        }
        self.notes.folder_rename_id = None;
        self.notes.error = None;
        self.notes.notice = Some(format!("已将文件夹重命名为「{name}」"));
        cx.notify();
    }

    fn request_delete_note_folder(&mut self, id: NoteFolderId, cx: &mut Context<Self>) {
        self.notes.folder_delete_confirm = Some(id);
        self.notes.folder_rename_id = None;
        self.notes.error = None;
        cx.notify();
    }

    fn cancel_delete_note_folder(&mut self, cx: &mut Context<Self>) {
        self.notes.folder_delete_confirm = None;
        self.notes.error = None;
        cx.notify();
    }

    fn confirm_delete_note_folder(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.notes.folder_delete_confirm.clone() else {
            return;
        };
        let Some(folder) = self
            .notes
            .folders
            .iter()
            .find(|folder| folder.id == id)
            .cloned()
        else {
            self.notes.folder_delete_confirm = None;
            self.notes.error = Some("要删除的文件夹已不存在".to_owned());
            cx.notify();
            return;
        };
        let subtree = note_folder_subtree(&self.notes.folders, &id);
        let filter_removed = matches!(
            &self.notes.folder_filter,
            NoteFolderFilter::Folder(filter_id) if subtree.contains(filter_id.as_str())
        );
        let (deleted_folders, unfiled_notes) = if self.notes.preview {
            let moved_notes = self
                .notes
                .notes
                .iter()
                .filter(|note| {
                    note.folder_id
                        .as_ref()
                        .is_some_and(|folder_id| subtree.contains(folder_id.as_str()))
                })
                .count();
            let now = preview_now_ms();
            self.notes
                .folders
                .retain(|folder| !subtree.contains(folder.id.as_str()));
            for note in &mut self.notes.notes {
                if note
                    .folder_id
                    .as_ref()
                    .is_some_and(|folder_id| subtree.contains(folder_id.as_str()))
                {
                    note.folder_id = None;
                    note.updated_at = now;
                }
            }
            (subtree.len(), moved_notes)
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.delete_note_folder_with_summary_blocking(&id) {
                Ok(summary) => {
                    self.notes.reload(&runtime);
                    (summary.deleted_folders, summary.unfiled_notes)
                }
                Err(error) => {
                    self.notes.error = Some(format!("删除文件夹失败: {error}"));
                    cx.notify();
                    return;
                }
            }
        } else {
            self.notes.error = Some("工作区已锁定，无法删除文件夹".to_owned());
            cx.notify();
            return;
        };
        if filter_removed {
            self.notes.folder_filter = NoteFolderFilter::Unfiled;
        }
        self.clear_deleted_folder_from_drafts(&subtree);
        self.notes.folder_delete_confirm = None;
        self.notes.error = None;
        self.notes.notice = Some(format!(
            "已删除文件夹「{}」（含 {} 个子文件夹），{} 条笔记已移至未归档",
            folder.name,
            deleted_folders.saturating_sub(1),
            unfiled_notes
        ));
        cx.notify();
    }

    fn clear_deleted_folder_from_drafts(
        &mut self,
        deleted_folders: &std::collections::HashSet<String>,
    ) {
        let affected = self
            .notes
            .drafts
            .iter()
            .filter(|(_, draft)| {
                draft
                    .folder_id
                    .as_ref()
                    .is_some_and(|folder_id| deleted_folders.contains(folder_id))
            })
            .map(|(id, draft)| {
                let mut draft = draft.clone();
                draft.folder_id = None;
                (id.clone(), draft)
            })
            .collect::<Vec<_>>();
        let runtime = self.open_runtime();
        for (draft_id, draft) in affected {
            if !self.notes.preview
                && let Some(runtime) = runtime.as_ref()
                && let Err(error) = runtime.save_note_draft_blocking(&draft)
            {
                self.notes.error = Some(format!("更新笔记草稿失败: {error}"));
                continue;
            }
            self.notes.drafts.insert(draft_id, draft);
        }
    }

    fn perform_note_transfer(
        &mut self,
        action: NoteTransferAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action == NoteTransferAction::ImportMarkdown {
            self.commit_current_note_draft(cx);
        }
        let path = Self::note_input_value(self.notes.transfer_path_input.as_ref(), cx)
            .trim()
            .to_owned();
        if path.is_empty() {
            self.notes.error = Some("请输入导入文件或导出目标的完整本地路径".to_owned());
            cx.notify();
            return;
        }
        if self.notes.preview {
            self.notes.error = Some("预览模式不会读写本地文件，请连接工作区后操作".to_owned());
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.notes.error = Some("工作区已锁定，无法导入或导出笔记".to_owned());
            cx.notify();
            return;
        };
        let destination = std::path::PathBuf::from(&path);
        match action {
            NoteTransferAction::ExportMarkdown => {
                let selected = match self.notes.export_scope {
                    NoteExportScope::Current => match self.notes.selected_note.clone() {
                        Some(id) => Some(vec![id]),
                        None => {
                            self.notes.error = Some("请选择要导出的当前笔记".to_owned());
                            cx.notify();
                            return;
                        }
                    },
                    NoteExportScope::All => None,
                };
                match runtime.export_notes_markdown_blocking(selected.as_deref(), &destination) {
                    Ok(exported) => {
                        self.notes.error = None;
                        self.notes.notice =
                            Some(format!("已导出 Markdown 到 {}", exported.display()));
                        self.model.activity = "笔记已导出 Markdown".to_owned();
                    }
                    Err(error) => {
                        self.notes.error = Some(format!("导出 Markdown 失败: {error}"));
                    }
                }
            }
            NoteTransferAction::ExportJson => {
                let selected = match self.notes.export_scope {
                    NoteExportScope::Current => match self.notes.selected_note.clone() {
                        Some(id) => Some(vec![id]),
                        None => {
                            self.notes.error = Some("请选择要导出的当前笔记".to_owned());
                            cx.notify();
                            return;
                        }
                    },
                    NoteExportScope::All => None,
                };
                match runtime.export_notes_json_blocking(selected.as_deref(), &destination) {
                    Ok(exported) => {
                        self.notes.error = None;
                        self.notes.notice = Some(format!("已导出 JSON 到 {}", exported.display()));
                        self.model.activity = "笔记已导出 JSON".to_owned();
                    }
                    Err(error) => {
                        self.notes.error = Some(format!("导出 JSON 失败: {error}"));
                    }
                }
            }
            NoteTransferAction::ImportMarkdown => {
                let fallback_folder = match &self.notes.folder_filter {
                    NoteFolderFilter::Folder(id) => Some(id.clone()),
                    _ => None,
                };
                match runtime.import_note_markdown_blocking(&destination, fallback_folder.as_ref())
                {
                    Ok(note) => {
                        self.notes.reload(&runtime);
                        self.notes.selected_note = Some(note.id.clone());
                        self.notes.show_preview = false;
                        self.sync_note_draft(&note, window, cx);
                        self.notes.error = None;
                        self.notes.notice = Some(format!("已从 Markdown 导入「{}」", note.title));
                        self.model.activity = "已导入 Markdown 笔记".to_owned();
                    }
                    Err(error) => {
                        self.notes.error = Some(format!("导入 Markdown 失败: {error}"));
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn notes_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = Self::note_input_value(self.notes.search_input.as_ref(), cx);
        let visible = self.notes.visible_notes(&query);
        let visible_empty = visible.is_empty();
        let selected = self.notes.selected_note().cloned();
        let folders = self.notes.folders.clone();
        let folder_filter = self.notes.folder_filter.clone();
        let (tag_options, host_options) = self.notes.note_filter_options();
        let visible_drafts = self.notes.visible_new_drafts();
        let filter_summary = self.notes.filter_summary();
        let base_count = if query.trim().is_empty() {
            format!("{} 条", self.notes.notes.len())
        } else {
            format!("{}/{} 条", visible.len(), self.notes.notes.len())
        };
        let count_label = filter_summary.map_or(base_count.clone(), |summary| {
            format!("{base_count} · {summary}")
        });
        let draft_label = self.notes.draft_status.label();
        let draft_color = match self.notes.draft_status {
            NoteDraftStatus::Clean => theme::text_faint(),
            NoteDraftStatus::Dirty => theme::warning(),
            NoteDraftStatus::Saved | NoteDraftStatus::Recovered => theme::success(),
        };

        let mut sidebar = v_flex()
            .w(px(304.))
            .h_full()
            .flex_shrink_0()
            .gap(px(10.))
            .p(px(14.))
            .border_r_1()
            .border_color(theme::hairline_soft())
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(theme::icon(IconName::FileText, 16., theme::accent()))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("笔记库"),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("note-new")
                            .secondary()
                            .h(px(30.))
                            .px(px(10.))
                            .on_click(cx.listener(|this, _, window, cx| this.new_note(window, cx)))
                            .label("新建"),
                    ),
            )
            .when_some(self.notes.search_input.as_ref(), |this, input| {
                this.child(Input::new(input).id("note-search").w_full())
            });

        let mut folder_rows = v_flex()
            .id("note-folder-list")
            .max_h(px(176.))
            .overflow_y_scroll()
            .gap(px(2.))
            .child(self.note_filter_row(
                "note-folder-all",
                "全部笔记",
                0,
                matches!(folder_filter, NoteFolderFilter::All),
                NoteFolderFilter::All,
                cx,
            ))
            .child(self.note_filter_row(
                "note-folder-unfiled",
                "未归档",
                0,
                matches!(folder_filter, NoteFolderFilter::Unfiled),
                NoteFolderFilter::Unfiled,
                cx,
            ));
        if folders.is_empty() {
            folder_rows = folder_rows.child(
                div()
                    .id("note-folder-empty")
                    .px(px(8.))
                    .py(px(5.))
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child("暂无文件夹，可输入名称创建")
                    .test_support(),
            );
        }
        for folder in &folders {
            let depth = folder_depth(&folders, folder);
            let active = folder_filter == NoteFolderFilter::Folder(folder.id.clone());
            folder_rows = folder_rows.child(self.note_folder_row(folder, depth, active, cx));
        }
        sidebar = sidebar.child(folder_rows);
        sidebar = sidebar.child(
            h_flex()
                .gap(px(6.))
                .when_some(self.notes.folder_input.as_ref(), |this, input| {
                    this.child(Input::new(input).id("note-folder-input").flex_1())
                })
                .child(
                    Button::new("note-folder-add")
                        .secondary()
                        .h(px(30.))
                        .px(px(9.))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.add_note_folder(window, cx)),
                        )
                        .label("+"),
                ),
        );
        if let Some(folder_id) = &self.notes.folder_rename_id
            && let Some(folder) = folders.iter().find(|folder| &folder.id == folder_id)
        {
            sidebar = sidebar.child(
                v_flex()
                    .id("note-folder-rename-panel")
                    .gap(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .p(px(8.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_muted())
                            .child(format!("重命名「{}」", folder.name)),
                    )
                    .when_some(self.notes.folder_rename_input.as_ref(), |this, input| {
                        this.child(Input::new(input).id("note-folder-rename-input").w_full())
                    })
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(
                                Button::new("note-folder-rename-save")
                                    .primary()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_note_folder_rename(cx)
                                    }))
                                    .label("保存"),
                            )
                            .child(
                                Button::new("note-folder-rename-cancel")
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_note_folder_rename(cx)
                                    }))
                                    .label("取消"),
                            ),
                    )
                    .test_support(),
            );
        }
        if let Some(folder_id) = &self.notes.folder_delete_confirm
            && let Some(folder) = folders.iter().find(|folder| &folder.id == folder_id)
        {
            let descendant_count = note_folder_subtree(&folders, folder_id)
                .len()
                .saturating_sub(1);
            sidebar = sidebar.child(
                v_flex()
                    .id("note-folder-delete-panel")
                    .gap(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::danger())
                    .p(px(9.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme::text_strong())
                            .child(format!("删除文件夹「{}」？", folder.name)),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .line_height(px(16.))
                            .text_color(theme::text_muted())
                            .child(format!(
                                "将同时删除 {descendant_count} 个子文件夹；其中的笔记会移至未归档，不会被删除。"
                            )),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(
                                Button::new("note-folder-delete-confirm")
                                    .primary()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete_note_folder(cx)
                                    }))
                                    .label("确认删除"),
                            )
                            .child(
                                Button::new("note-folder-delete-cancel")
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_delete_note_folder(cx)
                                    }))
                                    .label("取消"),
                            ),
                    )
                    .test_support(),
            );
        }

        if !tag_options.is_empty() {
            let mut tag_buttons = h_flex()
                .id("note-tag-filters")
                .w_full()
                .min_w(px(0.))
                .flex_wrap()
                .gap(px(5.))
                .test_support();
            let all_active = self.notes.tag_filter.is_none();
            let all_button = Button::new("note-tag-filter-all")
                .h(px(24.))
                .px(px(7.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.notes.tag_filter = None;
                    cx.notify();
                }))
                .label("全部");
            tag_buttons = tag_buttons.child(if all_active {
                all_button.secondary()
            } else {
                all_button.ghost()
            });
            for tag in tag_options {
                let active = self
                    .notes
                    .tag_filter
                    .as_deref()
                    .is_some_and(|current| current.eq_ignore_ascii_case(&tag));
                let filter = tag.clone();
                let button = Button::new(format!("note-tag-filter-{}", filter_token(&tag)))
                    .h(px(24.))
                    .px(px(7.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.notes.tag_filter = Some(filter.clone());
                        cx.notify();
                    }))
                    .label(format!("#{tag}"));
                tag_buttons = tag_buttons.child(if active {
                    button.secondary()
                } else {
                    button.ghost()
                });
            }
            sidebar = sidebar.child(
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child("按标签筛选"),
                    )
                    .child(tag_buttons),
            );
        }
        if !host_options.is_empty() || !matches!(self.notes.host_filter, NoteHostFilter::All) {
            let mut host_buttons = h_flex()
                .id("note-host-filters")
                .w_full()
                .min_w(px(0.))
                .flex_wrap()
                .gap(px(5.))
                .test_support();
            let all_active = matches!(self.notes.host_filter, NoteHostFilter::All);
            let all_button = Button::new("note-host-filter-all")
                .h(px(24.))
                .px(px(7.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.notes.host_filter = NoteHostFilter::All;
                    cx.notify();
                }))
                .label("全部主机");
            host_buttons = host_buttons.child(if all_active {
                all_button.secondary()
            } else {
                all_button.ghost()
            });
            let unbound_active = matches!(self.notes.host_filter, NoteHostFilter::Unbound);
            let unbound_button = Button::new("note-host-filter-unbound")
                .h(px(24.))
                .px(px(7.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.notes.host_filter = NoteHostFilter::Unbound;
                    cx.notify();
                }))
                .label("未绑定");
            host_buttons = host_buttons.child(if unbound_active {
                unbound_button.secondary()
            } else {
                unbound_button.ghost()
            });
            for host in host_options {
                let active = matches!(
                    &self.notes.host_filter,
                    NoteHostFilter::Host(current) if current.eq_ignore_ascii_case(&host)
                );
                let filter = NoteHostFilter::Host(host.clone());
                let button = Button::new(format!("note-host-filter-{}", filter_token(&host)))
                    .h(px(24.))
                    .px(px(7.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.notes.host_filter = filter.clone();
                        cx.notify();
                    }))
                    .label(host);
                host_buttons = host_buttons.child(if active {
                    button.secondary()
                } else {
                    button.ghost()
                });
            }
            sidebar = sidebar.child(
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child("按绑定主机筛选"),
                    )
                    .child(host_buttons),
            );
        }
        if self.notes.tag_filter.is_some() || !matches!(self.notes.host_filter, NoteHostFilter::All)
        {
            sidebar = sidebar.child(
                Button::new("note-filter-clear")
                    .ghost()
                    .h(px(24.))
                    .px(px(7.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.notes.tag_filter = None;
                        this.notes.host_filter = NoteHostFilter::All;
                        cx.notify();
                    }))
                    .label("清除标签/主机筛选"),
            );
        }

        if !visible_drafts.is_empty() {
            let mut draft_rows = v_flex()
                .id("note-draft-list")
                .max_h(px(92.))
                .overflow_y_scroll()
                .gap(px(3.));
            for draft in visible_drafts {
                let draft_id = draft.draft_id.clone();
                let label = if draft.title.trim().is_empty() {
                    "未命名草稿".to_owned()
                } else {
                    draft.title.clone()
                };
                draft_rows = draft_rows.child(
                    div()
                        .id(format!("note-draft-{}", filter_token(&draft_id)))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(7.))
                        .cursor_pointer()
                        .bg(theme::surface())
                        .hover(|style| style.bg(theme::surface_hover()))
                        .text_size(px(11.))
                        .text_color(theme::text_muted())
                        .child(format!("草稿 · {label}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_note_draft(&draft_id, window, cx)
                        }))
                        .test_support(),
                );
            }
            sidebar = sidebar.child(
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child("未保存草稿"),
                    )
                    .child(draft_rows),
            );
        }

        sidebar = sidebar.child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .child(
                    Button::new("note-filter-favorite")
                        .ghost()
                        .h(px(28.))
                        .px(px(8.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notes.favorite_only = !this.notes.favorite_only;
                            cx.notify();
                        }))
                        .label(if self.notes.favorite_only {
                            "仅收藏"
                        } else {
                            "全部"
                        }),
                )
                .child(
                    Button::new("note-sort")
                        .ghost()
                        .h(px(28.))
                        .px(px(8.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notes.sort = match this.notes.sort {
                                NoteSort::Recent => NoteSort::Updated,
                                NoteSort::Updated => NoteSort::Title,
                                NoteSort::Title => NoteSort::Favorite,
                                NoteSort::Favorite => NoteSort::Created,
                                NoteSort::Created => NoteSort::Recent,
                            };
                            cx.notify();
                        }))
                        .label(format!("排序 · {}", note_sort_label(self.notes.sort))),
                ),
        );

        let mut note_rows = v_flex()
            .id("notes-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(5.));
        for note in &visible {
            let active = selected.as_ref().is_some_and(|item| item.id == note.id);
            let id = note.id.clone();
            let favorite_id = note.id.clone();
            let pin_id = note.id.clone();
            note_rows = note_rows.child(
                h_flex()
                    .id(format!("note-row-{}", note.id.as_str()))
                    .items_center()
                    .gap(px(7.))
                    .px(px(9.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(if active {
                        theme::surface_hover()
                    } else {
                        theme::surface().opacity(0.)
                    })
                    .hover(|style| style.bg(theme::surface()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_note(id.clone(), window, cx)
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(3.))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.5))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child(note.title.clone()),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child(if note.summary.is_empty() {
                                        "空白笔记".to_owned()
                                    } else {
                                        note.summary.clone()
                                    }),
                            ),
                    )
                    .when(self.notes.drafts.contains_key(note.id.as_str()), |this| {
                        this.child(
                            div()
                                .id(format!("note-row-draft-{}", note.id.as_str()))
                                .rounded(px(4.))
                                .bg(theme::surface_inset())
                                .px(px(4.))
                                .py(px(1.))
                                .text_size(px(9.5))
                                .text_color(theme::warning())
                                .child("草稿")
                                .test_support(),
                        )
                    })
                    .child(
                        Button::new(format!("note-favorite-{}", favorite_id.as_str()))
                            .ghost()
                            .size(px(24.))
                            .rounded(px(6.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_note_flag(favorite_id.clone(), true, cx)
                            }))
                            .child(theme::icon(
                                if note.is_favorite {
                                    IconName::Star
                                } else {
                                    IconName::StarOff
                                },
                                12.,
                                if note.is_favorite {
                                    theme::warning()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .child(
                        Button::new(format!("note-pin-{}", pin_id.as_str()))
                            .ghost()
                            .size(px(24.))
                            .rounded(px(6.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_note_flag(pin_id.clone(), false, cx)
                            }))
                            .child(theme::icon(
                                if note.is_pinned {
                                    IconName::Pin
                                } else {
                                    IconName::PinOff
                                },
                                12.,
                                if note.is_pinned {
                                    theme::accent()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .test_support(),
            );
        }
        if visible_empty {
            note_rows = note_rows.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child("没有匹配的笔记"),
            );
        }
        sidebar = sidebar.child(note_rows);

        let mut editor = v_flex()
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .gap(px(12.))
            .p(px(20.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(9.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child(if selected.is_some() {
                                "编辑笔记"
                            } else {
                                "新建笔记"
                            }),
                    )
                    .child(
                        div()
                            .id("note-draft-status")
                            .text_size(px(10.5))
                            .text_color(draft_color)
                            .child(draft_label)
                            .test_support(),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child(count_label),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("note-transfer-toggle")
                            .ghost()
                            .h(px(30.))
                            .px(px(9.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.notes.transfer_open = !this.notes.transfer_open;
                                cx.notify();
                            }))
                            .label(if self.notes.transfer_open {
                                "收起导入/导出"
                            } else {
                                "导入/导出"
                            }),
                    )
                    .child(
                        Button::new("note-preview-toggle")
                            .secondary()
                            .h(px(30.))
                            .px(px(10.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.notes.show_preview = !this.notes.show_preview;
                                cx.notify();
                            }))
                            .label(if self.notes.show_preview {
                                "编辑"
                            } else {
                                "预览"
                            }),
                    )
                    .child(
                        Button::new("note-save")
                            .primary()
                            .h(px(30.))
                            .px(px(12.))
                            .on_click(cx.listener(|this, _, window, cx| this.save_note(window, cx)))
                            .label("保存"),
                    )
                    .when(selected.is_some(), |this| {
                        this.child(
                            Button::new("note-delete")
                                .ghost()
                                .h(px(30.))
                                .px(px(8.))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.delete_selected_note(window, cx)
                                }))
                                .child(theme::icon(IconName::Trash, 14., theme::danger())),
                        )
                    }),
            )
            .when_some(self.notes.error.clone(), |this, error| {
                this.child(notice_banner(theme::danger(), IconName::CircleAlert, error))
            })
            .when_some(self.notes.notice.clone(), |this, notice| {
                this.child(notice_banner(
                    theme::success(),
                    IconName::CircleCheck,
                    notice,
                ))
            });
        if self.notes.transfer_open {
            editor = editor.child(self.note_transfer_panel(cx));
        }
        if let Some(note) = selected.clone() {
            editor = editor.child(self.note_binding_summary(&note, cx));
        }

        if self.notes.show_preview {
            editor = editor.child(
                v_flex()
                    .id("note-md-preview")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .bg(theme::surface())
                    .p(px(18.))
                    .child(markdown_preview(&self.note_body_value(cx), cx))
                    .test_support(),
            );
        } else {
            editor = editor
                .child(
                    h_flex()
                        .gap(px(8.))
                        .when_some(self.notes.title_input.as_ref(), |this, input| {
                            this.child(Input::new(input).id("note-title-input").w_full())
                        }),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .when_some(self.notes.tags_input.as_ref(), |this, input| {
                            this.child(Input::new(input).id("note-tags-input").flex_1())
                        })
                        .when_some(self.notes.host_input.as_ref(), |this, input| {
                            this.child(Input::new(input).id("note-host-input").w(px(210.)))
                        })
                        .when_some(self.notes.path_input.as_ref(), |this, input| {
                            this.child(Input::new(input).id("note-path-input").w(px(230.)))
                        }),
                )
                .when_some(self.notes.body_input.as_ref(), |this, input| {
                    this.child(
                        div()
                            .id("note-body-input")
                            .w_full()
                            .flex_1()
                            .min_h(px(360.))
                            .child(
                                Textarea::new(input)
                                    .accessibility_id("note-body-editor")
                                    .w_full()
                                    .h_full(),
                            )
                            .test_support(),
                    )
                });
        }

        h_flex()
            .id("notes-view")
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .bg(theme::canvas())
            .child(sidebar)
            .child(editor)
            .test_support()
            .into_any_element()
    }

    fn note_filter_row(
        &self,
        id: &str,
        label: &str,
        depth: usize,
        active: bool,
        filter: NoteFolderFilter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id.to_owned())
            .h(px(28.))
            .pl(px(8. + depth as f32 * 12.))
            .pr(px(8.))
            .flex()
            .items_center()
            .rounded(px(7.))
            .cursor_pointer()
            .bg(if active {
                theme::surface_hover()
            } else {
                theme::surface().opacity(0.)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.notes.folder_filter = filter.clone();
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(if active {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(label.to_owned()),
            )
            .test_support()
            .into_any_element()
    }

    fn note_folder_row(
        &self,
        folder: &NoteFolder,
        depth: usize,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folder_id = folder.id.clone();
        let rename_id = folder.id.clone();
        let delete_id = folder.id.clone();
        h_flex()
            .id(format!("note-folder-{}", folder.id.as_str()))
            .h(px(28.))
            .items_center()
            .rounded(px(7.))
            .bg(if active {
                theme::surface_hover()
            } else {
                theme::surface().opacity(0.)
            })
            .hover(|style| style.bg(theme::surface()))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.notes.folder_filter = NoteFolderFilter::Folder(folder_id.clone());
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .pl(px(8. + depth as f32 * 12.))
                    .text_size(px(11.5))
                    .text_color(if active {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(folder.name.clone()),
            )
            .child(
                Button::new(format!("note-folder-rename-{}", folder.id.as_str()))
                    .ghost()
                    .size(px(22.))
                    .rounded(px(5.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_note_folder_rename(rename_id.clone(), window, cx)
                    }))
                    .child(theme::icon(IconName::Pencil, 11., theme::text_faint())),
            )
            .child(
                Button::new(format!("note-folder-delete-{}", folder.id.as_str()))
                    .ghost()
                    .size(px(22.))
                    .rounded(px(5.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_delete_note_folder(delete_id.clone(), cx)
                    }))
                    .child(theme::icon(IconName::Trash, 11., theme::danger())),
            )
            .child(div().w(px(4.)))
            .test_support()
            .into_any_element()
    }

    fn note_transfer_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let current_active = self.notes.export_scope == NoteExportScope::Current;
        let all_active = self.notes.export_scope == NoteExportScope::All;
        let current_button = Button::new("note-export-scope-current")
            .h(px(28.))
            .px(px(9.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.notes.export_scope = NoteExportScope::Current;
                cx.notify();
            }))
            .label("导出当前");
        let all_button = Button::new("note-export-scope-all")
            .h(px(28.))
            .px(px(9.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.notes.export_scope = NoteExportScope::All;
                cx.notify();
            }))
            .label("导出全部");
        v_flex()
            .id("note-transfer-panel")
            .gap(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface())
            .p(px(12.))
            .child(
                div()
                    .text_size(px(11.))
                    .line_height(px(17.))
                    .text_color(theme::text_muted())
                    .child("可导出 Markdown 或 JSON（当前/全部），并从 UTF-8 Markdown 导入。导出仅含标题、正文、标签、文件夹与主机/本地路径绑定，不包含密码、密钥或令牌；目标文件已存在时拒绝覆盖。"),
            )
            .when_some(self.notes.transfer_path_input.as_ref(), |this, input| {
                this.child(Input::new(input).id("note-transfer-path").w_full())
            })
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(if current_active {
                        current_button.secondary()
                    } else {
                        current_button.ghost()
                    })
                    .child(if all_active {
                        all_button.secondary()
                    } else {
                        all_button.ghost()
                    })
                    .child(div().w(px(1.)).h(px(20.)).bg(theme::hairline_soft()))
                    .child(
                        Button::new("note-export-markdown")
                            .secondary()
                            .h(px(28.))
                            .px(px(9.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.perform_note_transfer(
                                    NoteTransferAction::ExportMarkdown,
                                    window,
                                    cx,
                                )
                            }))
                            .label("导出 Markdown"),
                    )
                    .child(
                        Button::new("note-export-json")
                            .secondary()
                            .h(px(28.))
                            .px(px(9.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.perform_note_transfer(
                                    NoteTransferAction::ExportJson,
                                    window,
                                    cx,
                                )
                            }))
                            .label("导出 JSON"),
                    )
                    .child(
                        Button::new("note-import-markdown")
                            .ghost()
                            .h(px(28.))
                            .px(px(9.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.perform_note_transfer(
                                    NoteTransferAction::ImportMarkdown,
                                    window,
                                    cx,
                                )
                            }))
                            .label("导入 Markdown"),
                    )
            )
            .test_support()
            .into_any_element()
    }

    fn note_binding_summary(&self, note: &Note, cx: &mut Context<Self>) -> AnyElement {
        let host_id = note.host_id.trim().to_owned();
        let local_path = note.local_path.trim().to_owned();
        let folder = note
            .folder_id
            .as_ref()
            .and_then(|id| self.notes.folders.iter().find(|folder| &folder.id == id))
            .map(|folder| folder.name.clone());
        let host_action_host = host_id.clone();
        let mut has_folder = false;
        let mut row = h_flex()
            .id("note-binding-summary")
            .items_center()
            .gap(px(6.))
            .flex_wrap()
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme::text_faint())
                    .child("绑定"),
            );
        if let (Some(folder), Some(folder_id)) = (folder, note.folder_id.clone()) {
            has_folder = true;
            row = row.child(
                Button::new("note-binding-folder")
                    .ghost()
                    .h(px(24.))
                    .px(px(7.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.notes.folder_filter = NoteFolderFilter::Folder(folder_id.clone());
                        cx.notify();
                    }))
                    .label(format!("文件夹 · {folder}")),
            );
        }
        if !host_id.is_empty() {
            row = row.child(
                Button::new("note-binding-host")
                    .ghost()
                    .h(px(24.))
                    .px(px(7.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.notes.host_filter = NoteHostFilter::Host(host_action_host.clone());
                        cx.notify();
                    }))
                    .label(format!("主机 · {host_id}")),
            );
        }
        for tag in &note.tags {
            let filter = tag.clone();
            row = row.child(
                Button::new(format!("note-binding-tag-{}", filter_token(tag)))
                    .ghost()
                    .h(px(24.))
                    .px(px(7.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.notes.tag_filter = Some(filter.clone());
                        cx.notify();
                    }))
                    .label(format!("#{tag}")),
            );
        }
        if !local_path.is_empty() {
            row = row.child(
                div()
                    .id("note-binding-path")
                    .rounded(px(5.))
                    .bg(theme::surface_inset())
                    .px(px(6.))
                    .py(px(3.))
                    .font_family("monospace")
                    .text_size(px(10.5))
                    .text_color(theme::text_muted())
                    .child(format!("本地 · {local_path}"))
                    .test_support(),
            );
        }
        if !has_folder && host_id.is_empty() && note.tags.is_empty() && local_path.is_empty() {
            row = row.child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme::text_faint())
                    .child("尚未设置文件夹、主机、标签或本地路径"),
            );
        }
        row.test_support().into_any_element()
    }
}

fn folder_depth(folders: &[NoteFolder], folder: &NoteFolder) -> usize {
    let mut depth = 0;
    let mut parent = folder.parent_id.as_ref();
    while let Some(id) = parent {
        depth += 1;
        parent = folders
            .iter()
            .find(|item| &item.id == id)
            .and_then(|item| item.parent_id.as_ref());
        if depth > folders.len() {
            break;
        }
    }
    depth
}

fn note_folder_subtree(
    folders: &[NoteFolder],
    root_id: &NoteFolderId,
) -> std::collections::HashSet<String> {
    let mut subtree = std::collections::HashSet::from([root_id.as_str().to_owned()]);
    loop {
        let before = subtree.len();
        for folder in folders {
            if folder
                .parent_id
                .as_ref()
                .is_some_and(|parent_id| subtree.contains(parent_id.as_str()))
            {
                subtree.insert(folder.id.as_str().to_owned());
            }
        }
        if subtree.len() == before || subtree.len() > folders.len() {
            break;
        }
    }
    subtree
}

fn filter_token(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut token = String::new();
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || *byte == b'-' {
            token.push(char::from(*byte));
        } else {
            token.push('_');
            token.push(char::from(HEX[usize::from(byte >> 4)]));
            token.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    token
}

fn note_sort_label(sort: NoteSort) -> &'static str {
    match sort {
        NoteSort::Recent => "最近",
        NoteSort::Favorite => "收藏",
        NoteSort::Updated => "更新",
        NoteSort::Created => "创建",
        NoteSort::Title => "标题",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MarkdownBlock {
    Heading {
        level: usize,
        inlines: Vec<MarkdownInline>,
    },
    Paragraph(Vec<MarkdownInline>),
    Blockquote(Vec<MarkdownBlock>),
    List {
        ordered: bool,
        items: Vec<MarkdownListItem>,
    },
    CodeBlock {
        language: Option<String>,
        code: String,
    },
    HorizontalRule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MarkdownListItem {
    indent: usize,
    marker: String,
    inlines: Vec<MarkdownInline>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MarkdownInline {
    Text(String),
    Strong(Vec<MarkdownInline>),
    Emphasis(Vec<MarkdownInline>),
    Strike(Vec<MarkdownInline>),
    Code(String),
    Link {
        label: Vec<MarkdownInline>,
        destination: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedFence {
    marker: char,
    length: usize,
    language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RawListItem {
    indent: usize,
    ordered: bool,
    marker: String,
    content: String,
}

fn parse_markdown_blocks(body: &str) -> Vec<MarkdownBlock> {
    let lines = body
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect::<Vec<_>>();
    let mut blocks = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        let left_trimmed = line.trim_start();
        if let Some(fence) = parse_fence_open(left_trimmed) {
            index += 1;
            let mut code = Vec::new();
            while index < lines.len() {
                if is_fence_close(lines[index].trim(), &fence) {
                    index += 1;
                    break;
                }
                code.push(lines[index]);
                index += 1;
            }
            blocks.push(MarkdownBlock::CodeBlock {
                language: fence.language,
                code: code.join("\n"),
            });
            continue;
        }
        if let Some((level, heading)) = parse_markdown_heading(left_trimmed) {
            blocks.push(MarkdownBlock::Heading {
                level,
                inlines: parse_markdown_inlines(heading),
            });
            index += 1;
            continue;
        }
        if is_markdown_horizontal_rule(left_trimmed) {
            blocks.push(MarkdownBlock::HorizontalRule);
            index += 1;
            continue;
        }
        if strip_blockquote_line(line).is_some() {
            let mut quoted = Vec::new();
            while index < lines.len() {
                let Some(stripped) = strip_blockquote_line(lines[index]) else {
                    break;
                };
                quoted.push(stripped);
                index += 1;
            }
            blocks.push(MarkdownBlock::Blockquote(parse_markdown_blocks(
                &quoted.join("\n"),
            )));
            continue;
        }
        if let Some(first_item) = parse_raw_list_item(line) {
            let ordered = first_item.ordered;
            let mut items = Vec::new();
            while index < lines.len() {
                let Some(item) = parse_raw_list_item(lines[index]) else {
                    break;
                };
                if item.ordered != ordered {
                    break;
                }
                items.push(MarkdownListItem {
                    indent: item.indent,
                    marker: item.marker,
                    inlines: parse_markdown_inlines(&item.content),
                });
                index += 1;
            }
            blocks.push(MarkdownBlock::List { ordered, items });
            continue;
        }

        let mut paragraph = Vec::new();
        while index < lines.len() {
            let current = lines[index];
            if current.trim().is_empty() || line_starts_markdown_block(current) {
                break;
            }
            paragraph.push(current.trim());
            index += 1;
        }
        if paragraph.is_empty() {
            index += 1;
        } else {
            blocks.push(MarkdownBlock::Paragraph(parse_markdown_inlines(
                &paragraph.join(" "),
            )));
        }
    }
    blocks
}

fn line_starts_markdown_block(line: &str) -> bool {
    let trimmed = line.trim_start();
    parse_fence_open(trimmed).is_some()
        || parse_markdown_heading(trimmed).is_some()
        || is_markdown_horizontal_rule(trimmed)
        || strip_blockquote_line(line).is_some()
        || parse_raw_list_item(line).is_some()
}

fn parse_fence_open(line: &str) -> Option<ParsedFence> {
    let marker = line.chars().next()?;
    if !matches!(marker, '`' | '~') {
        return None;
    }
    let length = line
        .chars()
        .take_while(|character| *character == marker)
        .count();
    if length < 3 {
        return None;
    }
    let info = line.get(length..)?.trim();
    if marker == '`' && info.contains('`') {
        return None;
    }
    let language = info
        .split_whitespace()
        .next()
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 32
                && value.chars().all(|character| {
                    character.is_ascii_alphanumeric()
                        || matches!(character, '_' | '+' | '-' | '#' | '.')
                })
        })
        .map(str::to_owned);
    Some(ParsedFence {
        marker,
        length,
        language,
    })
}

fn is_fence_close(line: &str, fence: &ParsedFence) -> bool {
    let length = line
        .chars()
        .take_while(|character| *character == fence.marker)
        .count();
    length >= fence.length
        && line
            .get(length..)
            .is_some_and(|rest| rest.trim().is_empty())
}

fn parse_markdown_heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = line.get(hashes..)?.trim_start();
    if rest.is_empty() {
        return None;
    }
    let heading = rest.trim_end_matches('#').trim();
    (!heading.is_empty()).then_some((hashes, heading))
}

fn is_markdown_horizontal_rule(line: &str) -> bool {
    let compact = line
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<Vec<_>>();
    compact.len() >= 3
        && compact
            .iter()
            .all(|character| matches!(character, '-' | '*' | '_'))
        && compact.iter().all(|character| *character == compact[0])
}

fn strip_blockquote_line(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let rest = trimmed.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

fn parse_raw_list_item(line: &str) -> Option<RawListItem> {
    let mut indent_columns = 0;
    let mut byte_offset = 0;
    for character in line.chars() {
        match character {
            ' ' => {
                indent_columns += 1;
                byte_offset += 1;
            }
            '\t' => {
                indent_columns += 4;
                byte_offset += 1;
            }
            _ => break,
        }
    }
    let rest = line.get(byte_offset..)?;
    let mut ordered = false;
    let mut marker;
    let mut content;
    let bytes = rest.as_bytes();
    if matches!(bytes.first(), Some(b'-' | b'*' | b'+'))
        && matches!(bytes.get(1), Some(b' ' | b'\t'))
    {
        marker = "•".to_owned();
        content = rest.get(2..)?.trim_start();
    } else {
        let digits = bytes
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let separator = bytes.get(digits).copied();
        if digits == 0
            || !matches!(separator, Some(b'.' | b')'))
            || !matches!(bytes.get(digits + 1), Some(b' ' | b'\t'))
        {
            return None;
        }
        ordered = true;
        marker = format!(
            "{}{}",
            rest.get(..digits)?,
            char::from(separator.expect("separator"))
        );
        content = rest.get(digits + 2..)?.trim_start();
    }
    if let Some(task) = content.strip_prefix("[ ] ") {
        marker = "☐".to_owned();
        content = task.trim_start();
    } else if let Some(task) = content
        .strip_prefix("[x] ")
        .or_else(|| content.strip_prefix("[X] "))
    {
        marker = "☑".to_owned();
        content = task.trim_start();
    }
    Some(RawListItem {
        indent: (indent_columns / 2).min(8),
        ordered,
        marker,
        content: content.to_owned(),
    })
}

fn parse_markdown_inlines(text: &str) -> Vec<MarkdownInline> {
    let characters = text.chars().collect::<Vec<_>>();
    parse_inline_characters(&characters, 0)
}

fn parse_inline_characters(characters: &[char], depth: usize) -> Vec<MarkdownInline> {
    const MAX_INLINE_DEPTH: usize = 4;
    let mut output = Vec::new();
    let mut text = String::new();
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '\\'
            && characters
                .get(index + 1)
                .is_some_and(|character| character.is_ascii_punctuation())
        {
            text.push(characters[index + 1]);
            index += 2;
            continue;
        }
        if characters[index] == '`' {
            let run = characters[index..]
                .iter()
                .take_while(|character| **character == '`')
                .count();
            if let Some(end) = find_code_span(characters, index + run, run) {
                flush_inline_text(&mut output, &mut text);
                output.push(MarkdownInline::Code(
                    characters[index + run..end].iter().collect(),
                ));
                index = end + run;
                continue;
            }
        }
        if depth < MAX_INLINE_DEPTH {
            if characters[index] == '!'
                && characters.get(index + 1) == Some(&'[')
                && let Some((link, next)) = parse_inline_link(characters, index + 1, depth + 1)
            {
                flush_inline_text(&mut output, &mut text);
                output.push(link);
                index = next;
                continue;
            }
            if characters[index] == '['
                && let Some((link, next)) = parse_inline_link(characters, index, depth + 1)
            {
                flush_inline_text(&mut output, &mut text);
                output.push(link);
                index = next;
                continue;
            }
            if let Some((marker_length, variant)) = inline_pair_marker(characters, index)
                && let Some(end) = find_delimiter(
                    characters,
                    index + marker_length,
                    &characters[index..index + marker_length],
                )
                && end > index + marker_length
            {
                let inner =
                    parse_inline_characters(&characters[index + marker_length..end], depth + 1);
                flush_inline_text(&mut output, &mut text);
                output.push(match variant {
                    InlinePair::Strong => MarkdownInline::Strong(inner),
                    InlinePair::Strike => MarkdownInline::Strike(inner),
                });
                index = end + marker_length;
                continue;
            }
            if matches!(characters[index], '*' | '_')
                && (characters[index] != '_'
                    || index == 0
                    || !characters[index - 1].is_alphanumeric())
                && let Some(end) = find_single_emphasis(characters, index + 1, characters[index])
            {
                let inner = parse_inline_characters(&characters[index + 1..end], depth + 1);
                flush_inline_text(&mut output, &mut text);
                output.push(MarkdownInline::Emphasis(inner));
                index = end + 1;
                continue;
            }
        }
        if characters[index] == '<'
            && let Some(relative_end) = characters[index + 1..]
                .iter()
                .position(|character| *character == '>')
        {
            let end = index + 1 + relative_end;
            let candidate = characters[index + 1..end].iter().collect::<String>();
            if candidate.contains(':') && !candidate.chars().any(char::is_whitespace) {
                flush_inline_text(&mut output, &mut text);
                output.push(MarkdownInline::Link {
                    label: vec![MarkdownInline::Text(candidate.clone())],
                    destination: sanitize_markdown_destination(&candidate),
                });
                index = end + 1;
                continue;
            }
        }
        if matches!(characters[index], '\n' | '\r') {
            text.push(' ');
        } else {
            text.push(characters[index]);
        }
        index += 1;
    }
    flush_inline_text(&mut output, &mut text);
    output
}

#[derive(Debug, Clone, Copy)]
enum InlinePair {
    Strong,
    Strike,
}

fn inline_pair_marker(characters: &[char], index: usize) -> Option<(usize, InlinePair)> {
    let marker = *characters.get(index)?;
    if matches!(marker, '*' | '_') && characters.get(index + 1) == Some(&marker) {
        if marker == '_' && index > 0 && characters[index - 1].is_alphanumeric() {
            return None;
        }
        return Some((2, InlinePair::Strong));
    }
    if marker == '~' && characters.get(index + 1) == Some(&'~') {
        return Some((2, InlinePair::Strike));
    }
    None
}

fn find_code_span(characters: &[char], start: usize, run: usize) -> Option<usize> {
    let mut index = start;
    while index + run <= characters.len() {
        if characters[index..index + run]
            .iter()
            .all(|character| *character == '`')
            && (index == 0 || characters[index - 1] != '`')
            && (index + run == characters.len() || characters[index + run] != '`')
        {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn find_delimiter(characters: &[char], start: usize, delimiter: &[char]) -> Option<usize> {
    let mut index = start;
    while index + delimiter.len() <= characters.len() {
        if characters[index..index + delimiter.len()] == *delimiter
            && !is_escaped_character(characters, index)
        {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn find_single_emphasis(characters: &[char], start: usize, marker: char) -> Option<usize> {
    let mut index = start;
    while index < characters.len() {
        if characters[index] == marker
            && !is_escaped_character(characters, index)
            && characters.get(index.wrapping_sub(1)) != Some(&marker)
            && characters.get(index + 1) != Some(&marker)
        {
            if marker == '_'
                && characters
                    .get(index + 1)
                    .is_some_and(|character| character.is_alphanumeric())
            {
                index += 1;
                continue;
            }
            return Some(index);
        }
        index += 1;
    }
    None
}

fn parse_inline_link(
    characters: &[char],
    open_bracket: usize,
    depth: usize,
) -> Option<(MarkdownInline, usize)> {
    if characters.get(open_bracket) != Some(&'[') {
        return None;
    }
    let mut bracket_depth = 0;
    let mut label_end = None;
    let mut index = open_bracket + 1;
    while index < characters.len() {
        if is_escaped_character(characters, index) {
            index += 1;
            continue;
        }
        match characters[index] {
            '[' => bracket_depth += 1,
            ']' if bracket_depth == 0 => {
                label_end = Some(index);
                break;
            }
            ']' => bracket_depth -= 1,
            _ => {}
        }
        index += 1;
    }
    let label_end = label_end?;
    if characters.get(label_end + 1) != Some(&'(') {
        return None;
    }
    let mut parenthesis_depth = 0;
    let mut destination_end = None;
    index = label_end + 2;
    while index < characters.len() {
        if is_escaped_character(characters, index) {
            index += 1;
            continue;
        }
        match characters[index] {
            '(' => parenthesis_depth += 1,
            ')' if parenthesis_depth == 0 => {
                destination_end = Some(index);
                break;
            }
            ')' => parenthesis_depth -= 1,
            _ => {}
        }
        index += 1;
    }
    let destination_end = destination_end?;
    let raw_destination = characters[label_end + 2..destination_end]
        .iter()
        .collect::<String>();
    let label = parse_inline_characters(&characters[open_bracket + 1..label_end], depth);
    Some((
        MarkdownInline::Link {
            label,
            destination: sanitize_markdown_destination(&raw_destination),
        },
        destination_end + 1,
    ))
}

fn is_escaped_character(characters: &[char], index: usize) -> bool {
    let mut backslashes = 0;
    let mut cursor = index;
    while cursor > 0 && characters[cursor - 1] == '\\' {
        backslashes += 1;
        cursor -= 1;
    }
    backslashes % 2 == 1
}

fn flush_inline_text(output: &mut Vec<MarkdownInline>, text: &mut String) {
    if text.is_empty() {
        return;
    }
    let value = std::mem::take(text);
    if let Some(MarkdownInline::Text(previous)) = output.last_mut() {
        previous.push_str(&value);
    } else {
        output.push(MarkdownInline::Text(value));
    }
}

fn sanitize_markdown_destination(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = if let Some(without_open) = trimmed.strip_prefix('<') {
        let end = without_open.find('>')?;
        &without_open[..end]
    } else {
        let candidate = trimmed.split_whitespace().next()?;
        let remainder = trimmed[candidate.len()..].trim_start();
        if !remainder.is_empty()
            && !(remainder.starts_with('"')
                || remainder.starts_with('\'')
                || remainder.starts_with('('))
        {
            return None;
        }
        candidate
    };
    if candidate.is_empty()
        || candidate.len() > 2_048
        || candidate
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        || candidate
            .chars()
            .any(|character| matches!(character, '\\' | '"' | '\'' | '<' | '>'))
    {
        return None;
    }
    let lower = candidate.to_ascii_lowercase();
    let authority = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let authority = authority.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') || authority.starts_with(':') {
        return None;
    }
    let host = if authority.starts_with('[') {
        authority
            .find(']')
            .map(|end| &authority[..=end])
            .unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    if host.is_empty() || host == "." || host == ".." {
        return None;
    }
    Some(candidate.to_owned())
}

fn markdown_preview(body: &str, cx: &mut Context<OrbitShell>) -> AnyElement {
    let blocks = parse_markdown_blocks(body);
    let mut link_index = 0;
    let children = render_markdown_blocks(&blocks, cx, &mut link_index);
    let mut preview = v_flex().w_full().gap(px(10.)).children(children);
    if blocks.is_empty() {
        preview = preview.child(
            div()
                .text_size(px(13.))
                .text_color(theme::text_faint())
                .child("开始输入 Markdown，切换预览查看排版。"),
        );
    }
    preview.into_any_element()
}

fn render_markdown_blocks(
    blocks: &[MarkdownBlock],
    cx: &mut Context<OrbitShell>,
    link_index: &mut usize,
) -> Vec<AnyElement> {
    blocks
        .iter()
        .map(|block| render_markdown_block(block, cx, link_index))
        .collect()
}

fn render_markdown_block(
    block: &MarkdownBlock,
    cx: &mut Context<OrbitShell>,
    link_index: &mut usize,
) -> AnyElement {
    match block {
        MarkdownBlock::Heading { level, inlines } => div()
            .w_full()
            .text_size(px(match level {
                1 => 23.,
                2 => 19.,
                3 => 17.,
                _ => 15.,
            }))
            .font_semibold()
            .text_color(theme::text_strong())
            .child(render_markdown_inlines(inlines, cx, link_index))
            .into_any_element(),
        MarkdownBlock::Paragraph(inlines) => div()
            .w_full()
            .text_size(px(13.))
            .line_height(px(21.))
            .text_color(theme::text_body())
            .child(render_markdown_inlines(inlines, cx, link_index))
            .into_any_element(),
        MarkdownBlock::Blockquote(blocks) => {
            let children = render_markdown_blocks(blocks, cx, link_index);
            v_flex()
                .w_full()
                .gap(px(6.))
                .border_l_2()
                .border_color(theme::accent())
                .pl(px(12.))
                .py(px(2.))
                .when(children.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::text_faint())
                            .child("空引用"),
                    )
                })
                .children(children)
                .into_any_element()
        }
        MarkdownBlock::List { items, .. } => {
            let mut list = v_flex().w_full().gap(px(4.));
            for item in items {
                list = list.child(
                    h_flex()
                        .items_start()
                        .gap(px(8.))
                        .pl(px(item.indent as f32 * 16.))
                        .child(
                            div()
                                .min_w(px(18.))
                                .text_size(px(12.5))
                                .text_color(theme::accent())
                                .child(item.marker.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .text_color(theme::text_body())
                                .child(render_markdown_inlines(&item.inlines, cx, link_index)),
                        ),
                );
            }
            list.into_any_element()
        }
        MarkdownBlock::CodeBlock { language, code } => {
            let mut block = v_flex()
                .w_full()
                .rounded(px(8.))
                .bg(theme::surface_inset())
                .overflow_hidden();
            if let Some(language) = language {
                block = block.child(
                    h_flex()
                        .px(px(12.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(theme::hairline_soft())
                        .text_size(px(10.5))
                        .text_color(theme::text_faint())
                        .child(format!("代码 · {language}")),
                );
            }
            block
                .child(
                    div()
                        .w_full()
                        .p(px(12.))
                        .font_family("monospace")
                        .text_size(px(12.))
                        .line_height(px(19.))
                        .text_color(theme::text_body())
                        .child(code.clone()),
                )
                .into_any_element()
        }
        MarkdownBlock::HorizontalRule => div()
            .w_full()
            .h(px(1.))
            .bg(theme::hairline_soft())
            .into_any_element(),
    }
}

fn render_markdown_inlines(
    inlines: &[MarkdownInline],
    cx: &mut Context<OrbitShell>,
    link_index: &mut usize,
) -> AnyElement {
    h_flex()
        .flex_wrap()
        .items_center()
        .gap(px(2.))
        .children(
            inlines
                .iter()
                .map(|inline| render_markdown_inline(inline, cx, link_index)),
        )
        .into_any_element()
}

fn render_markdown_inline(
    inline: &MarkdownInline,
    cx: &mut Context<OrbitShell>,
    link_index: &mut usize,
) -> AnyElement {
    match inline {
        MarkdownInline::Text(text) => div().child(text.clone()).into_any_element(),
        MarkdownInline::Strong(children) => div()
            .font_semibold()
            .child(render_markdown_inlines(children, cx, link_index))
            .into_any_element(),
        MarkdownInline::Emphasis(children) => div()
            .italic()
            .child(render_markdown_inlines(children, cx, link_index))
            .into_any_element(),
        MarkdownInline::Strike(children) => div()
            .line_through()
            .child(render_markdown_inlines(children, cx, link_index))
            .into_any_element(),
        MarkdownInline::Code(code) => div()
            .rounded(px(4.))
            .bg(theme::surface_inset())
            .px(px(4.))
            .py(px(1.))
            .font_family("monospace")
            .text_size(px(11.5))
            .text_color(theme::accent())
            .child(code.clone())
            .into_any_element(),
        MarkdownInline::Link { label, destination } => {
            let current_index = *link_index;
            *link_index += 1;
            if let Some(url) = destination {
                let click_url = url.clone();
                h_flex()
                    .id(format!("note-md-link-{current_index}"))
                    .items_center()
                    .gap(px(3.))
                    .cursor_pointer()
                    .underline()
                    .text_color(theme::accent())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.open_url(&click_url);
                        this.notes.notice = Some(format!("已打开链接：{click_url}"));
                        cx.notify();
                    }))
                    .child(render_markdown_inlines(label, cx, link_index))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(format!("↗ {}", truncate_url(url))),
                    )
                    .test_support()
                    .into_any_element()
            } else {
                h_flex()
                    .id(format!("note-md-link-blocked-{current_index}"))
                    .items_center()
                    .gap(px(4.))
                    .child(render_markdown_inlines(label, cx, link_index))
                    .child(
                        div()
                            .rounded(px(4.))
                            .bg(theme::surface_inset())
                            .px(px(4.))
                            .py(px(1.))
                            .text_size(px(10.))
                            .text_color(theme::danger())
                            .child("已拦截不安全链接"),
                    )
                    .test_support()
                    .into_any_element()
            }
        }
    }
}

fn truncate_url(url: &str) -> String {
    if url.chars().count() <= 72 {
        return url.to_owned();
    }
    let mut truncated = url.chars().take(69).collect::<String>();
    truncated.push('…');
    truncated
}

fn preview_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{
        MarkdownBlock, MarkdownInline, NoteDraftStatus, NoteHostFilter, OrbitShell, filter_token,
        note_folder_subtree, parse_markdown_blocks, sanitize_markdown_destination,
    };
    use crate::model::AppSection;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use orbit_domain::{NoteFolder, NoteFolderId, NoteInput, SecretString};
    use orbit_runtime::{NativeRuntime, RuntimePaths};
    use tempfile::tempdir;

    fn link_destinations(inlines: &[MarkdownInline], destinations: &mut Vec<Option<String>>) {
        for inline in inlines {
            match inline {
                MarkdownInline::Link { label, destination } => {
                    destinations.push(destination.clone());
                    link_destinations(label, destinations);
                }
                MarkdownInline::Strong(children)
                | MarkdownInline::Emphasis(children)
                | MarkdownInline::Strike(children) => {
                    link_destinations(children, destinations);
                }
                MarkdownInline::Text(_) | MarkdownInline::Code(_) => {}
            }
        }
    }

    #[test]
    fn markdown_blocks_inline_styles_and_safe_links_are_parsed() {
        let markdown = r#"# 一级标题
## 二级标题

> 引用 **重点**

1. 第一项
2. 第二项

- 无序
  - 嵌套
- [x] 已完成

`inline_code` **strong** *em* ~~strike~~ [安全](https://example.com/docs "docs") [危险](javascript:alert(1))

```rust
fn main() {}
```

---
"#;
        let blocks = parse_markdown_blocks(markdown);
        assert!(matches!(blocks[0], MarkdownBlock::Heading { level: 1, .. }));
        assert!(matches!(blocks[1], MarkdownBlock::Heading { level: 2, .. }));
        assert!(matches!(blocks[2], MarkdownBlock::Blockquote(_)));
        assert!(matches!(
            &blocks[3],
            MarkdownBlock::List { ordered: true, items } if items.len() == 2
        ));
        assert!(matches!(
            &blocks[4],
            MarkdownBlock::List { ordered: false, items }
                if items.len() == 3
                    && items[1].indent == 1
                    && items[2].marker == "☑"
        ));
        let MarkdownBlock::Paragraph(inlines) = &blocks[5] else {
            panic!("paragraph block");
        };
        assert!(
            inlines.iter().any(
                |inline| matches!(inline, MarkdownInline::Code(code) if code == "inline_code")
            )
        );
        assert!(
            inlines
                .iter()
                .any(|inline| matches!(inline, MarkdownInline::Strong(_)))
        );
        assert!(
            inlines
                .iter()
                .any(|inline| matches!(inline, MarkdownInline::Emphasis(_)))
        );
        assert!(
            inlines
                .iter()
                .any(|inline| matches!(inline, MarkdownInline::Strike(_)))
        );
        let mut destinations = Vec::new();
        link_destinations(inlines, &mut destinations);
        assert_eq!(
            destinations,
            vec![Some("https://example.com/docs".to_owned()), None]
        );
        assert!(matches!(
            &blocks[6],
            MarkdownBlock::CodeBlock {
                language: Some(language),
                code
            } if language == "rust" && code == "fn main() {}"
        ));
        assert_eq!(blocks[7], MarkdownBlock::HorizontalRule);
    }

    #[test]
    fn markdown_link_sanitizer_allows_http_and_rejects_active_content() {
        assert_eq!(
            sanitize_markdown_destination("https://example.com/a?b=1#c"),
            Some("https://example.com/a?b=1#c".to_owned())
        );
        assert_eq!(
            sanitize_markdown_destination("HTTPS://example.com/path"),
            Some("HTTPS://example.com/path".to_owned())
        );
        assert_eq!(
            sanitize_markdown_destination("<http://127.0.0.1:8080/status>"),
            Some("http://127.0.0.1:8080/status".to_owned())
        );
        for unsafe_url in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "file:///etc/passwd",
            "vbscript:msgbox(1)",
            "mailto:ops@example.com",
            "//example.com/path",
            "https://user:password@example.com/path",
            "https://",
            "http://",
            "https://exa mple.com",
        ] {
            assert_eq!(
                sanitize_markdown_destination(unsafe_url),
                None,
                "{unsafe_url}"
            );
        }
    }

    #[test]
    fn folder_subtree_and_filter_tokens_are_stable() {
        let root = NoteFolder::create(NoteFolderId::parse("root").expect("id"), "Root", None, 0, 1)
            .expect("root");
        let child = NoteFolder::create(
            NoteFolderId::parse("child").expect("id"),
            "Child",
            Some(root.id.clone()),
            0,
            2,
        )
        .expect("child");
        let other = NoteFolder::create(
            NoteFolderId::parse("other").expect("id"),
            "Other",
            None,
            1,
            3,
        )
        .expect("other");
        let subtree = note_folder_subtree(&[root.clone(), child.clone(), other], &root.id);
        assert!(subtree.contains("root"));
        assert!(subtree.contains("child"));
        assert!(!subtree.contains("other"));
        assert_eq!(filter_token("prod"), "prod");
        assert_eq!(filter_token("edge-gateway-01"), "edge-gateway-01");
        assert_ne!(filter_token("a/b"), filter_token("a_b"));
        assert_ne!(filter_token("a b"), filter_token("a-b"));
    }

    #[gpui_kit::test]
    fn notes_filters_folder_management_bindings_and_markdown_preview(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
        cx.update(|window, app| {
            window.render_frame(app);
            view.update(app, |shell, cx| {
                shell.model.select_section(AppSection::Notes);
                cx.notify();
            });
            window.render_frame(app);
            assert!(window.try_find("note-draft-status").is_some());
            assert!(window.try_find("note-tag-filters").is_some());
            assert!(window.try_find("note-host-filters").is_some());
            assert!(window.try_find("note-binding-summary").is_some());
            assert!(window.try_find("note-binding-host").is_some());
            assert!(window.try_find("note-binding-path").is_some());
            assert!(
                window
                    .try_find("note-folder-rename-preview-folder-linux")
                    .is_some()
            );
            assert!(
                window
                    .try_find("note-folder-delete-preview-folder-linux")
                    .is_some()
            );

            window.click("note-tag-filter-db", app);
            window.render_frame(app);
            assert_eq!(view.read(app).notes.tag_filter.as_deref(), Some("db"));
            assert!(
                window
                    .try_find("note-row-preview-note-database")
                    .is_some()
            );
            assert!(
                window
                    .try_find("note-row-preview-note-network")
                    .is_none()
            );
            window.click("note-tag-filter-all", app);
            window.render_frame(app);
            window.click("note-host-filter-edge-gateway-01", app);
            window.render_frame(app);
            assert_eq!(
                view.read(app).notes.host_filter,
                NoteHostFilter::Host("edge-gateway-01".to_owned())
            );
            assert!(window.try_find("note-filter-clear").is_some());
            window.click("note-filter-clear", app);
            window.render_frame(app);

            window.click("note-folder-rename-preview-folder-linux", app);
            window.render_frame(app);
            assert!(window.try_find("note-folder-rename-panel").is_some());
            let rename = view
                .read(app)
                .notes
                .folder_rename_input
                .clone()
                .expect("rename input");
            rename.update(app, |state, cx| {
                state.set_value("Linux Ops", window, cx);
            });
            window.click("note-folder-rename-save", app);
            window.render_frame(app);
            assert!(window.try_find("note-folder-rename-panel").is_none());
            assert!(
                view.read(app)
                    .notes
                    .folders
                    .iter()
                    .any(|folder| folder.name == "Linux Ops")
            );

            let folder_input = view
                .read(app)
                .notes
                .folder_input
                .clone()
                .expect("folder input");
            folder_input.update(app, |state, cx| {
                state.set_value("Runbooks", window, cx);
            });
            window.click("note-folder-add", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .notes
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("同名"))
            );
            folder_input.update(app, |state, cx| state.set_value("", window, cx));

            window.click("note-folder-delete-preview-folder-runbooks", app);
            window.render_frame(app);
            assert!(window.try_find("note-folder-delete-panel").is_some());
            window.click("note-folder-delete-cancel", app);
            window.render_frame(app);
            assert!(window.try_find("note-folder-delete-panel").is_none());
            assert_eq!(view.read(app).notes.folders.len(), 2);

            window.click("note-folder-delete-preview-folder-runbooks", app);
            window.render_frame(app);
            window.click("note-folder-delete-confirm", app);
            window.render_frame(app);
            assert!(view.read(app).notes.folders.is_empty());
            assert!(view.read(app).notes.notes.iter().all(|note| note.folder_id.is_none()));
            assert_eq!(view.read(app).notes.notes.len(), 3);
            assert!(
                view.read(app)
                    .notes
                    .notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("移至未归档"))
            );

            let body = view.read(app).notes.body_input.clone().expect("body");
            body.update(app, |state, cx| {
                state.set_value(
                    "# 数据库巡检\n\n> 值班重点\n\n- 检查复制\n\n1. 确认日志\n\n`SELECT now();` [文档](https://example.com/docs) [坏链接](javascript:alert(1))\n\n```sql\nSELECT 1;\n```",
                    window,
                    cx,
                );
            });
            window.render_frame(app);
            window.click("note-preview-toggle", app);
            window.render_frame(app);
            assert!(window.try_find("note-md-preview").is_some());
            assert!(window.try_find("note-md-link-0").is_some());
            assert!(window.try_find("note-md-link-blocked-1").is_some());
            window.click("note-preview-toggle", app);
            window.render_frame(app);

            window.click("note-transfer-toggle", app);
            window.render_frame(app);
            assert!(window.try_find("note-transfer-panel").is_some());
            assert!(window.try_find("note-transfer-path").is_some());
            assert!(window.try_find("note-export-scope-current").is_some());
            assert!(window.try_find("note-export-scope-all").is_some());
            assert!(window.try_find("note-export-markdown").is_some());
            assert!(window.try_find("note-export-json").is_some());
            assert!(window.try_find("note-import-markdown").is_some());
        });
    }

    #[gpui_kit::test]
    fn notes_runtime_recovers_drafts_exports_and_imports(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let directory = tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(directory.path().join("data")))
                .expect("runtime");
        let runtime_check = runtime.clone();
        let first = runtime
            .create_note_blocking(NoteInput {
                title: "第一篇".to_owned(),
                body: SecretString::from("# 第一篇\n\n已保存正文"),
                host_id: "edge-01".to_owned(),
                tags: vec!["prod".to_owned()],
                is_pinned: true,
                ..NoteInput::default()
            })
            .expect("first note");
        let second = runtime
            .create_note_blocking(NoteInput {
                title: "第二篇".to_owned(),
                body: SecretString::from("# 第二篇\n\n第二篇正文"),
                host_id: "edge-02".to_owned(),
                tags: vec!["oncall".to_owned()],
                ..NoteInput::default()
            })
            .expect("second note");
        let (view, cx) =
            cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));

        cx.update(|window, app| {
            window.render_frame(app);
            view.update(app, |shell, cx| {
                shell.model.select_section(AppSection::Notes);
                cx.notify();
            });
            window.render_frame(app);
            assert!(window.try_find("note-tag-filter-prod").is_some());
            assert!(window.try_find("note-tag-filter-oncall").is_some());
            assert!(window.try_find("note-host-filter-edge-02").is_some());

            window.click(format!("note-row-{}", first.id.as_str()), app);
            window.render_frame(app);
            let body = view.read(app).notes.body_input.clone().expect("body");
            body.update(app, |state, cx| {
                state.set_value("# 第一篇\n\n未保存草稿正文_UI_RECOVERY", window, cx);
            });
            view.update(app, |shell, cx| shell.on_note_editor_changed(cx));
            window.render_frame(app);
            assert!(view.read(app).notes.note_dirty);
            assert_eq!(view.read(app).notes.draft_status, NoteDraftStatus::Dirty);

            window.click(format!("note-row-{}", second.id.as_str()), app);
            window.render_frame(app);
            assert!(
                runtime_check
                    .list_note_drafts_blocking()
                    .expect("persisted drafts")
                    .iter()
                    .any(|draft| draft.draft_id == first.id.as_str()
                        && draft.body.expose().contains("UI_RECOVERY"))
            );
            let draft_dir = runtime_check.paths().data_dir.join("note-drafts");
            for entry in std::fs::read_dir(&draft_dir).expect("draft dir") {
                let bytes = std::fs::read(entry.expect("entry").path()).expect("draft bytes");
                assert!(!bytes.windows(11).any(|window| window == b"UI_RECOVERY"));
            }

            window.click(format!("note-row-{}", first.id.as_str()), app);
            window.render_frame(app);
            let recovered = view.read(app).notes.body_input.clone().expect("body");
            assert!(
                recovered
                    .read(app)
                    .value()
                    .to_string()
                    .contains("UI_RECOVERY")
            );
            assert_eq!(
                view.read(app).notes.draft_status,
                NoteDraftStatus::Recovered
            );
            window.click("note-save", app);
            window.render_frame(app);
            assert!(
                runtime_check
                    .list_note_drafts_blocking()
                    .expect("cleared drafts")
                    .is_empty()
            );
            assert!(
                runtime_check
                    .get_note_blocking(&first.id)
                    .expect("note")
                    .expect("saved note")
                    .body
                    .expose()
                    .contains("UI_RECOVERY")
            );

            window.click("note-transfer-toggle", app);
            window.render_frame(app);
            let transfer = view
                .read(app)
                .notes
                .transfer_path_input
                .clone()
                .expect("transfer input");
            let export_path = directory.path().join("ui-export.json");
            transfer.update(app, |state, cx| {
                state.set_value(export_path.to_string_lossy().into_owned(), window, cx);
            });
            window.click("note-export-scope-current", app);
            window.click("note-export-json", app);
            window.render_frame(app);
            let exported: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&export_path).expect("UI export"))
                    .expect("export JSON");
            assert_eq!(exported["notes"].as_array().expect("notes").len(), 1);
            assert_eq!(exported["notes"][0]["id"], first.id.as_str());

            window.click("note-export-json", app);
            window.render_frame(app);
            assert!(
                view.read(app)
                    .notes
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("拒绝覆盖"))
            );

            let import_path = directory.path().join("ui-import.md");
            std::fs::write(
                &import_path,
                "---\ntitle: \"界面导入\"\ntags: [\"imported\"]\n---\n\n# 界面导入\n\n导入正文",
            )
            .expect("import markdown");
            transfer.update(app, |state, cx| {
                state.set_value(import_path.to_string_lossy().into_owned(), window, cx);
            });
            window.click("note-import-markdown", app);
            window.render_frame(app);
            assert!(view.read(app).notes.error.is_none());
            assert!(
                view.read(app)
                    .notes
                    .notes
                    .iter()
                    .any(|note| note.title == "界面导入")
            );
        });
    }
}

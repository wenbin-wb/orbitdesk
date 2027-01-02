//! Native recycle bin: metadata, local payload lifecycle, policy and batch actions.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use orbit_domain::{
    MachineId, Note, TrashBatchDeleteRequest, TrashBatchRestoreRequest, TrashBatchResult,
    TrashDeletePolicy, TrashEntry, TrashId, TrashKind, TrashPolicy, TrashQuery,
    TrashRestoreConflict, TrashRestorePolicy,
};
use orbit_runtime::TrashUsage;

use super::*;

const BYTES_PER_GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrashSourceMode {
    All,
    Local,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrashDateFilter {
    All,
    Last24Hours,
    Last7Days,
    Last30Days,
    OlderThan30Days,
}

pub(super) struct TrashWorkbench {
    pub(super) preview: bool,
    pub(super) entries: Vec<TrashEntry>,
    pub(super) policy: TrashPolicy,
    pub(super) usage: TrashUsage,
    pub(super) selected_ids: HashSet<TrashId>,
    pub(super) kind_filter: Option<TrashKind>,
    pub(super) source_filter: TrashSourceMode,
    pub(super) date_filter: TrashDateFilter,
    pub(super) restore_conflict: TrashRestoreConflict,
    pub(super) delete_confirm: Option<Vec<TrashId>>,
    pub(super) search_input: Option<Entity<InputState>>,
    pub(super) search_subscription: Option<Subscription>,
    pub(super) retention_input: Option<Entity<InputState>>,
    pub(super) max_gb_input: Option<Entity<InputState>>,
    pub(super) max_entries_input: Option<Entity<InputState>>,
    pub(super) local_path_input: Option<Entity<InputState>>,
    pub(super) auto_purge: bool,
    pub(super) notice: Option<String>,
    pub(super) error: Option<String>,
    pub(super) preview_note_payloads: Vec<(TrashId, Note)>,
}

impl TrashWorkbench {
    pub(super) fn empty(preview: bool) -> Self {
        Self {
            preview,
            entries: Vec::new(),
            policy: TrashPolicy::default(),
            usage: TrashUsage {
                entry_count: 0,
                total_bytes: 0,
                expired_count: 0,
            },
            selected_ids: HashSet::new(),
            kind_filter: None,
            source_filter: TrashSourceMode::All,
            date_filter: TrashDateFilter::All,
            restore_conflict: TrashRestoreConflict::Fail,
            delete_confirm: None,
            search_input: None,
            search_subscription: None,
            retention_input: None,
            max_gb_input: None,
            max_entries_input: None,
            local_path_input: None,
            auto_purge: true,
            notice: None,
            error: None,
            preview_note_payloads: Vec::new(),
        }
    }

    pub(super) fn preview() -> Self {
        let now = preview_now_ms();
        let policy = TrashPolicy::default();
        let mut preview = Self::empty(true);
        preview.policy = policy;
        preview.auto_purge = true;
        preview.entries = vec![
            TrashEntry::new(
                TrashId::parse("trash-preview-config").expect("trash id"),
                TrashKind::File,
                "/srv/app/config.yml",
                "objects/trash-preview-config",
                4_096,
                now - 3_600_000,
                None,
                None,
                ["prod", "config"],
                "旧配置回滚点",
            )
            .expect("trash preview entry"),
            TrashEntry::new(
                TrashId::parse("trash-preview-remote").expect("trash id"),
                TrashKind::File,
                "/var/log/nginx/access.log.1",
                "objects/trash-preview-remote",
                12_582_912,
                now - 86_400_000,
                None,
                Some(MachineId::parse("edge-gateway-01").expect("node")),
                ["ops"],
                "远端日志归档（仅元数据流程）",
            )
            .expect("trash preview entry"),
        ];
        let note = Note::create(
            orbit_domain::NoteId::parse("preview-trashed-note").expect("note id"),
            orbit_domain::NoteInput {
                title: "旧的应急手册".to_owned(),
                body: orbit_domain::SecretString::from("# 旧的应急手册\n\n这是可恢复的预览笔记。"),
                tags: vec!["oncall".to_owned()],
                ..orbit_domain::NoteInput::default()
            },
            now - 720_000,
        )
        .expect("preview note");
        let note_entry = TrashEntry::new(
            TrashId::parse("trash-preview-note").expect("trash id"),
            TrashKind::Note,
            "notes/preview-trashed-note",
            "notes/preview-trashed-note",
            64,
            now - 720_000,
            None,
            None,
            ["oncall"],
            "旧的应急手册",
        )
        .expect("trash note entry");
        preview
            .preview_note_payloads
            .push((note_entry.id.clone(), note));
        preview.entries.push(note_entry);
        preview.recalculate_usage(now);
        preview.notice = Some("预览模式：本地文件操作仅模拟元数据流程。".to_owned());
        preview
    }

    pub(super) fn from_runtime(runtime: &NativeRuntime) -> Self {
        let mut trash = Self::empty(false);
        trash.reload(runtime);
        trash
    }

    pub(super) fn reload(&mut self, runtime: &NativeRuntime) {
        match runtime.list_trash_blocking(&TrashQuery::default()) {
            Ok(entries) => self.entries = entries,
            Err(error) => self.error = Some(format!("读取回收站失败 ({}): {error}", error.code())),
        }
        match runtime.trash_policy_blocking() {
            Ok(policy) => {
                self.auto_purge = policy.auto_purge_expired;
                self.policy = policy;
            }
            Err(error) => {
                self.error = Some(format!("读取保留策略失败 ({}): {error}", error.code()))
            }
        }
        match runtime.trash_usage_blocking() {
            Ok(usage) => self.usage = usage,
            Err(error) => self.error = Some(format!("统计回收站失败 ({}): {error}", error.code())),
        }
        self.selected_ids
            .retain(|id| self.entries.iter().any(|entry| &entry.id == id));
    }

    pub(super) fn preview_push_note(&mut self, note: Note, entry: TrashEntry) {
        if !self.entries.iter().any(|item| item.id == entry.id) {
            self.preview_note_payloads.push((entry.id.clone(), note));
            self.entries.push(entry);
        }
        self.recalculate_usage(preview_now_ms());
    }

    fn recalculate_usage(&mut self, now: i64) {
        self.usage = TrashUsage {
            entry_count: u64::try_from(self.entries.len()).unwrap_or(u64::MAX),
            total_bytes: self
                .entries
                .iter()
                .fold(0_u64, |total, entry| total.saturating_add(entry.size_bytes)),
            expired_count: u64::try_from(
                self.entries
                    .iter()
                    .filter(|entry| entry.is_expired(now))
                    .count(),
            )
            .unwrap_or(u64::MAX),
        };
    }

    fn visible_entries(&self, query: &str) -> Vec<TrashEntry> {
        let query = query.trim().to_lowercase();
        let now = preview_now_ms();
        let mut entries = self
            .entries
            .iter()
            .filter(|entry| self.kind_filter.is_none_or(|kind| entry.kind == kind))
            .filter(|entry| match self.source_filter {
                TrashSourceMode::All => true,
                TrashSourceMode::Local => entry.source_node_id.is_none(),
                TrashSourceMode::Remote => entry.source_node_id.is_some(),
            })
            .filter(|entry| match self.date_filter {
                TrashDateFilter::All => true,
                TrashDateFilter::Last24Hours => entry.deleted_at >= now - 86_400_000,
                TrashDateFilter::Last7Days => entry.deleted_at >= now - 7 * 86_400_000,
                TrashDateFilter::Last30Days => entry.deleted_at >= now - 30 * 86_400_000,
                TrashDateFilter::OlderThan30Days => entry.deleted_at < now - 30 * 86_400_000,
            })
            .filter(|entry| query.is_empty() || entry.matches_search(&query))
            .cloned()
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| {
            right
                .deleted_at
                .cmp(&left.deleted_at)
                .then_with(|| left.id.as_str().cmp(right.id.as_str()))
        });
        entries
    }

    fn preview_policy_evictions(&self) -> Vec<TrashId> {
        let now = preview_now_ms();
        let mut evictions = Vec::new();
        let mut remaining = Vec::new();
        for entry in &self.entries {
            if self.auto_purge && entry.is_expired(now) {
                evictions.push(entry.id.clone());
            } else {
                remaining.push(entry.clone());
            }
        }
        remaining.sort_by(|left, right| {
            left.deleted_at
                .cmp(&right.deleted_at)
                .then_with(|| left.id.as_str().cmp(right.id.as_str()))
        });
        let mut count = remaining.len() as u64;
        let mut bytes = remaining
            .iter()
            .fold(0_u64, |total, entry| total.saturating_add(entry.size_bytes));
        for entry in remaining {
            let over_count = self
                .policy
                .max_entries
                .is_some_and(|limit| count > u64::from(limit));
            let over_bytes = self
                .policy
                .max_total_bytes
                .is_some_and(|limit| bytes > limit);
            if !over_count && !over_bytes {
                break;
            }
            evictions.push(entry.id);
            count = count.saturating_sub(1);
            bytes = bytes.saturating_sub(entry.size_bytes);
        }
        evictions
    }
}

impl OrbitShell {
    pub(super) fn ensure_trash_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut sync_policy = false;
        if self.trash.search_input.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("搜索路径、标签或备注…"));
            let subscription = cx.subscribe(&input, |_this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.trash.search_input = Some(input);
            self.trash.search_subscription = Some(subscription);
        }
        if self.trash.retention_input.is_none() {
            self.trash.retention_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("保留天数")));
            sync_policy = true;
        }
        if self.trash.max_gb_input.is_none() {
            self.trash.max_gb_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("容量 GiB（留空不限）")));
            sync_policy = true;
        }
        if self.trash.max_entries_input.is_none() {
            self.trash.max_entries_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("条数（留空不限）")));
            sync_policy = true;
        }
        if self.trash.local_path_input.is_none() {
            self.trash.local_path_input = Some(cx.new(|cx| {
                InputState::new(window, cx).placeholder("要移入回收站的本机文件或目录…")
            }));
        }
        if sync_policy {
            self.sync_trash_policy_inputs(window, cx);
        }
    }

    fn sync_trash_policy_inputs(&self, window: &mut Window, cx: &mut App) {
        if let Some(input) = &self.trash.retention_input {
            input.update(cx, |state, cx| {
                state.set_value(self.trash.policy.retention_days.to_string(), window, cx);
            });
        }
        if let Some(input) = &self.trash.max_gb_input {
            let value = self
                .trash
                .policy
                .max_total_bytes
                .map(|bytes| format!("{:.2}", bytes as f64 / BYTES_PER_GIB))
                .unwrap_or_default();
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        if let Some(input) = &self.trash.max_entries_input {
            let value = self
                .trash
                .policy
                .max_entries
                .map(|value| value.to_string())
                .unwrap_or_default();
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
    }

    pub(super) fn refresh_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let RuntimeBinding::Open { runtime } = self.binding.clone() {
            self.trash.reload(&runtime);
            self.trash.error = None;
            self.sync_trash_policy_inputs(window, cx);
        }
        cx.notify();
    }

    fn toggle_trash_selection(&mut self, id: TrashId, cx: &mut Context<Self>) {
        if !self.trash.selected_ids.remove(&id) {
            self.trash.selected_ids.insert(id);
        }
        self.trash.delete_confirm = None;
        cx.notify();
    }

    fn toggle_all_trash_selection(&mut self, cx: &mut Context<Self>) {
        let query = Self::trash_input_value(self.trash.search_input.as_ref(), cx);
        let visible = self
            .trash
            .visible_entries(&query)
            .into_iter()
            .map(|entry| entry.id)
            .collect::<Vec<_>>();
        if visible
            .iter()
            .all(|id| self.trash.selected_ids.contains(id))
        {
            self.trash.selected_ids.clear();
        } else {
            self.trash.selected_ids = visible.into_iter().collect();
        }
        self.trash.delete_confirm = None;
        cx.notify();
    }

    pub(super) fn restore_selected_trash(&mut self, cx: &mut Context<Self>) {
        let ids = self.trash.selected_ids.iter().cloned().collect::<Vec<_>>();
        if ids.is_empty() {
            self.trash.notice = Some("请先选择要还原的条目".to_owned());
            cx.notify();
            return;
        }
        let conflict = self.trash.restore_conflict;
        if self.trash.preview {
            let result = TrashBatchResult {
                requested: ids.len(),
                succeeded: ids
                    .iter()
                    .map(|id| orbit_domain::TrashBatchSuccess {
                        id: id.clone(),
                        action: orbit_domain::TrashBatchAction::Restored,
                        destination_path: None,
                    })
                    .collect(),
                failed: Vec::new(),
            };
            self.apply_preview_restore(&ids, cx);
            self.trash.notice = Some(format!("已还原 {} 项", result.succeeded.len()));
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.restore_trash_entries_blocking(TrashBatchRestoreRequest {
                ids,
                policy: TrashRestorePolicy { conflict },
                occupied_paths: Vec::new(),
            }) {
                Ok(result) => {
                    let failed = result.failed.len();
                    self.trash.notice = Some(if failed == 0 {
                        format!("已还原 {} 项", result.succeeded.len())
                    } else {
                        format!("已还原 {} 项，{} 项失败", result.succeeded.len(), failed)
                    });
                    self.trash.error = result
                        .failed
                        .first()
                        .map(|failure| format!("{}: {}", failure.code.as_str(), failure.message));
                    self.trash.reload(&runtime);
                }
                Err(error) => self.trash.error = Some(format!("还原失败: {error}")),
            }
        }
        self.trash.selected_ids.clear();
        self.trash.delete_confirm = None;
        cx.notify();
    }

    fn apply_preview_restore(&mut self, ids: &[TrashId], cx: &mut Context<Self>) {
        let restored = ids.iter().cloned().collect::<HashSet<_>>();
        self.trash
            .entries
            .retain(|entry| !restored.contains(&entry.id));
        let mut remaining_payloads = Vec::new();
        for (entry_id, note) in std::mem::take(&mut self.trash.preview_note_payloads) {
            if restored.contains(&entry_id) {
                if !self.notes.notes.iter().any(|item| item.id == note.id) {
                    self.notes.notes.push(note);
                }
            } else {
                remaining_payloads.push((entry_id, note));
            }
        }
        self.trash.preview_note_payloads = remaining_payloads;
        self.trash.recalculate_usage(preview_now_ms());
        self.notes.notice = Some("已从回收站恢复笔记".to_owned());
        cx.notify();
    }

    pub(super) fn request_delete_selected_trash(&mut self, cx: &mut Context<Self>) {
        let ids = self.trash.selected_ids.iter().cloned().collect::<Vec<_>>();
        if ids.is_empty() {
            self.trash.notice = Some("请先选择要永久删除的条目".to_owned());
        } else {
            self.trash.delete_confirm = Some(ids);
            self.trash.error = None;
        }
        cx.notify();
    }

    pub(super) fn cancel_delete_trash(&mut self, cx: &mut Context<Self>) {
        self.trash.delete_confirm = None;
        cx.notify();
    }

    pub(super) fn confirm_delete_trash(&mut self, cx: &mut Context<Self>) {
        let Some(ids) = self.trash.delete_confirm.clone() else {
            return;
        };
        if self.trash.preview {
            self.remove_preview_entries(&ids, false);
            self.trash.notice = Some(format!("已永久删除 {} 项", ids.len()));
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.delete_trash_entries_blocking(TrashBatchDeleteRequest {
                ids,
                policy: TrashDeletePolicy::Immediate,
            }) {
                Ok(result) => {
                    self.trash.notice = Some(if result.failed.is_empty() {
                        format!("已永久删除 {} 项", result.succeeded.len())
                    } else {
                        format!(
                            "已永久删除 {} 项，{} 项失败",
                            result.succeeded.len(),
                            result.failed.len()
                        )
                    });
                    self.trash.error = result
                        .failed
                        .first()
                        .map(|failure| format!("{}: {}", failure.code.as_str(), failure.message));
                    self.trash.reload(&runtime);
                }
                Err(error) => self.trash.error = Some(format!("永久删除失败: {error}")),
            }
        }
        self.trash.selected_ids.clear();
        self.trash.delete_confirm = None;
        cx.notify();
    }

    fn remove_preview_entries(&mut self, ids: &[TrashId], restore: bool) {
        let removed = ids.iter().cloned().collect::<HashSet<_>>();
        self.trash
            .entries
            .retain(|entry| !removed.contains(&entry.id));
        let mut remaining_payloads = Vec::new();
        for (entry_id, note) in std::mem::take(&mut self.trash.preview_note_payloads) {
            if removed.contains(&entry_id) {
                if restore && !self.notes.notes.iter().any(|item| item.id == note.id) {
                    self.notes.notes.push(note);
                }
            } else {
                remaining_payloads.push((entry_id, note));
            }
        }
        self.trash.preview_note_payloads = remaining_payloads;
        self.trash.recalculate_usage(preview_now_ms());
    }

    pub(super) fn cleanup_expired_trash(&mut self, cx: &mut Context<Self>) {
        if self.trash.preview {
            let now = preview_now_ms();
            let expired = self
                .trash
                .entries
                .iter()
                .filter(|entry| entry.is_expired(now))
                .map(|entry| entry.id.clone())
                .collect::<Vec<_>>();
            self.remove_preview_entries(&expired, false);
            self.trash.notice = Some(format!("已清理 {} 项到期记录", expired.len()));
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.cleanup_expired_trash_blocking() {
                Ok(result) => {
                    self.trash.notice =
                        Some(format!("已清理 {} 项到期记录", result.succeeded.len()));
                    self.trash.reload(&runtime);
                }
                Err(error) => self.trash.error = Some(format!("清理到期记录失败: {error}")),
            }
        }
        cx.notify();
    }

    pub(super) fn add_local_path_to_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = Self::trash_input_value(self.trash.local_path_input.as_ref(), cx)
            .trim()
            .to_owned();
        if path.is_empty() {
            self.trash.error = Some("请输入本机文件或目录路径".to_owned());
            cx.notify();
            return;
        }
        if self.trash.preview {
            let id = TrashId::generate();
            match TrashEntry::new(
                id.clone(),
                TrashKind::File,
                &path,
                format!("objects/{id}"),
                0,
                preview_now_ms(),
                None,
                None,
                Vec::<String>::new(),
                "预览模式模拟条目",
            ) {
                Ok(entry) => {
                    self.trash.entries.push(entry);
                    self.trash.recalculate_usage(preview_now_ms());
                    self.trash.notice = Some("预览模式：已模拟加入回收站".to_owned());
                    self.trash.error = None;
                }
                Err(error) => self.trash.error = Some(format!("路径无效: {error}")),
            }
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.move_local_path_to_trash_blocking(
                &PathBuf::from(path),
                None,
                Vec::new(),
                None,
            ) {
                Ok(moved) => {
                    self.trash.notice = Some(format!("已移入回收站：{}", moved.entry.id));
                    self.trash.error = None;
                    self.trash.reload(&runtime);
                }
                Err(error) => self.trash.error = Some(format!("移入回收站失败: {error}")),
            }
        }
        if let Some(input) = &self.trash.local_path_input {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    pub(super) fn enforce_trash_policy(&mut self, cx: &mut Context<Self>) {
        if self.trash.preview {
            let evictions = self.trash.preview_policy_evictions();
            self.remove_preview_entries(&evictions, false);
            self.trash.notice = Some(format!("已按保留策略清理 {} 项", evictions.len()));
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.enforce_trash_policy_blocking() {
                Ok(result) => {
                    self.trash.notice =
                        Some(format!("已按保留策略清理 {} 项", result.succeeded.len()));
                    self.trash.reload(&runtime);
                }
                Err(error) => self.trash.error = Some(format!("执行保留策略失败: {error}")),
            }
        }
        self.trash.selected_ids.clear();
        self.trash.delete_confirm = None;
        cx.notify();
    }

    fn trash_input_value(input: Option<&Entity<InputState>>, cx: &App) -> String {
        input
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default()
    }

    pub(super) fn save_trash_policy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let retention_text = Self::trash_input_value(self.trash.retention_input.as_ref(), cx);
        let max_gb_text = Self::trash_input_value(self.trash.max_gb_input.as_ref(), cx);
        let max_entries_text = Self::trash_input_value(self.trash.max_entries_input.as_ref(), cx);
        let retention_days = match retention_text.trim().parse::<u32>() {
            Ok(value) if (1..=3_650).contains(&value) => value,
            _ => {
                self.trash.error = Some("保留天数必须在 1-3650 之间".to_owned());
                cx.notify();
                return;
            }
        };
        let max_total_bytes = if max_gb_text.trim().is_empty() {
            None
        } else {
            match max_gb_text.trim().parse::<f64>() {
                Ok(value) if (0.0..=1024.0).contains(&value) => {
                    Some((value * BYTES_PER_GIB).round() as u64)
                }
                _ => {
                    self.trash.error = Some("容量上限必须是 0-1024 GiB 的数字".to_owned());
                    cx.notify();
                    return;
                }
            }
        };
        let max_entries = if max_entries_text.trim().is_empty() {
            None
        } else {
            match max_entries_text.trim().parse::<u32>() {
                Ok(value) if value > 0 => Some(value),
                _ => {
                    self.trash.error = Some("条数上限必须大于 0 或留空".to_owned());
                    cx.notify();
                    return;
                }
            }
        };
        let mut policy = TrashPolicy {
            retention_days,
            max_total_bytes,
            max_entries,
            auto_purge_expired: self.trash.auto_purge,
            ..TrashPolicy::default()
        };
        if self.trash.preview {
            policy.updated_at = preview_now_ms();
            self.trash.policy = policy;
            self.trash.notice = Some("预览模式：保留策略已更新".to_owned());
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.save_trash_policy_blocking(policy) {
                Ok(saved) => {
                    self.trash.policy = saved;
                    self.trash.notice = Some("保留策略已保存".to_owned());
                    self.trash.reload(&runtime);
                    self.sync_trash_policy_inputs(window, cx);
                }
                Err(error) => self.trash.error = Some(format!("保存保留策略失败: {error}")),
            }
        }
        self.trash.error = None;
        cx.notify();
    }

    pub(super) fn trash_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = Self::trash_input_value(self.trash.search_input.as_ref(), cx);
        let visible = self.trash.visible_entries(&query);
        let visible_empty = visible.is_empty();
        let selected_count = self.trash.selected_ids.len();
        let all_visible_selected = !visible.is_empty()
            && visible
                .iter()
                .all(|entry| self.trash.selected_ids.contains(&entry.id));

        let mut root = v_flex()
            .id("trash-view")
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .gap(px(12.))
            .p(px(20.))
            .bg(theme::canvas());
        root = root.child(
            h_flex()
                .items_center()
                .gap(px(10.))
                .child(theme::icon(IconName::Trash, 18., theme::danger()))
                .child(
                    div()
                        .text_size(px(18.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("回收站"),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child(format!(
                            "{} 条 · {} · {} 项已到期",
                            self.trash.usage.entry_count,
                            format_bytes(self.trash.usage.total_bytes),
                            self.trash.usage.expired_count
                        )),
                )
                .child(div().flex_1())
                .child(
                    Button::new("trash-select-all")
                        .ghost()
                        .h(px(30.))
                        .px(px(9.))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_all_trash_selection(cx)))
                        .label(if all_visible_selected {
                            "取消全选"
                        } else {
                            "全选"
                        }),
                )
                .child(
                    Button::new("trash-restore")
                        .secondary()
                        .h(px(30.))
                        .px(px(11.))
                        .disabled(selected_count == 0)
                        .on_click(cx.listener(|this, _, _, cx| this.restore_selected_trash(cx)))
                        .label(format!(
                            "还原{}",
                            if selected_count > 0 {
                                format!(" ({selected_count})")
                            } else {
                                String::new()
                            }
                        )),
                )
                .child(
                    Button::new("trash-delete")
                        .secondary()
                        .h(px(30.))
                        .px(px(11.))
                        .disabled(selected_count == 0)
                        .on_click(
                            cx.listener(|this, _, _, cx| this.request_delete_selected_trash(cx)),
                        )
                        .label("永久删除"),
                )
                .child(
                    Button::new("trash-cleanup")
                        .ghost()
                        .h(px(30.))
                        .px(px(9.))
                        .on_click(cx.listener(|this, _, _, cx| this.cleanup_expired_trash(cx)))
                        .label("清理到期"),
                ),
        );
        root = root.child(
            h_flex()
                .items_center()
                .gap(px(8.))
                .when_some(self.trash.local_path_input.as_ref(), |this, input| {
                    this.child(Input::new(input).id("trash-local-path").w(px(420.)))
                })
                .child(
                    Button::new("trash-local-add")
                        .secondary()
                        .h(px(30.))
                        .px(px(10.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_local_path_to_trash(window, cx)
                        }))
                        .label("移入回收站"),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_faint())
                        .child("本机条目会真正移动 payload；远端条目仅管理元数据。"),
                ),
        );
        root = root.child(
            h_flex()
                .items_center()
                .gap(px(8.))
                .when_some(self.trash.search_input.as_ref(), |this, input| {
                    this.child(Input::new(input).id("trash-search").w(px(280.)))
                })
                .child(trash_filter_button(
                    "trash-kind-all",
                    "全部类型",
                    self.trash.kind_filter.is_none(),
                    cx.listener(|this, _, _, cx| {
                        this.trash.kind_filter = None;
                        cx.notify();
                    }),
                ))
                .child(trash_filter_button(
                    "trash-kind-file",
                    "文件",
                    self.trash.kind_filter == Some(TrashKind::File),
                    cx.listener(|this, _, _, cx| {
                        this.trash.kind_filter = Some(TrashKind::File);
                        cx.notify();
                    }),
                ))
                .child(trash_filter_button(
                    "trash-kind-directory",
                    "目录",
                    self.trash.kind_filter == Some(TrashKind::Directory),
                    cx.listener(|this, _, _, cx| {
                        this.trash.kind_filter = Some(TrashKind::Directory);
                        cx.notify();
                    }),
                ))
                .child(trash_filter_button(
                    "trash-kind-note",
                    "笔记",
                    self.trash.kind_filter == Some(TrashKind::Note),
                    cx.listener(|this, _, _, cx| {
                        this.trash.kind_filter = Some(TrashKind::Note);
                        cx.notify();
                    }),
                ))
                .child(
                    Button::new("trash-conflict-toggle")
                        .ghost()
                        .h(px(28.))
                        .px(px(8.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trash.restore_conflict = match this.trash.restore_conflict {
                                TrashRestoreConflict::Fail => TrashRestoreConflict::Rename,
                                TrashRestoreConflict::Rename => TrashRestoreConflict::Fail,
                            };
                            cx.notify();
                        }))
                        .label(match self.trash.restore_conflict {
                            TrashRestoreConflict::Fail => "冲突：保守",
                            TrashRestoreConflict::Rename => "冲突：自动重命名",
                        }),
                ),
        );
        root = root.child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .child(trash_filter_button(
                    "trash-source-all",
                    "全部来源",
                    self.trash.source_filter == TrashSourceMode::All,
                    cx.listener(|this, _, _, cx| {
                        this.trash.source_filter = TrashSourceMode::All;
                        cx.notify();
                    }),
                ))
                .child(trash_filter_button(
                    "trash-source-local",
                    "本机",
                    self.trash.source_filter == TrashSourceMode::Local,
                    cx.listener(|this, _, _, cx| {
                        this.trash.source_filter = TrashSourceMode::Local;
                        cx.notify();
                    }),
                ))
                .child(trash_filter_button(
                    "trash-source-remote",
                    "远端",
                    self.trash.source_filter == TrashSourceMode::Remote,
                    cx.listener(|this, _, _, cx| {
                        this.trash.source_filter = TrashSourceMode::Remote;
                        cx.notify();
                    }),
                ))
                .child(div().w(px(8.)))
                .child(trash_filter_button(
                    "trash-date-all",
                    "全部时间",
                    self.trash.date_filter == TrashDateFilter::All,
                    cx.listener(|this, _, _, cx| {
                        this.trash.date_filter = TrashDateFilter::All;
                        cx.notify();
                    }),
                ))
                .child(trash_filter_button(
                    "trash-date-24h",
                    "24 小时",
                    self.trash.date_filter == TrashDateFilter::Last24Hours,
                    cx.listener(|this, _, _, cx| {
                        this.trash.date_filter = TrashDateFilter::Last24Hours;
                        cx.notify();
                    }),
                ))
                .child(trash_filter_button(
                    "trash-date-7d",
                    "7 天",
                    self.trash.date_filter == TrashDateFilter::Last7Days,
                    cx.listener(|this, _, _, cx| {
                        this.trash.date_filter = TrashDateFilter::Last7Days;
                        cx.notify();
                    }),
                ))
                .child(trash_filter_button(
                    "trash-date-30d",
                    "30 天",
                    self.trash.date_filter == TrashDateFilter::Last30Days,
                    cx.listener(|this, _, _, cx| {
                        this.trash.date_filter = TrashDateFilter::Last30Days;
                        cx.notify();
                    }),
                ))
                .child(trash_filter_button(
                    "trash-date-older",
                    "30 天前",
                    self.trash.date_filter == TrashDateFilter::OlderThan30Days,
                    cx.listener(|this, _, _, cx| {
                        this.trash.date_filter = TrashDateFilter::OlderThan30Days;
                        cx.notify();
                    }),
                )),
        );
        root = root.when_some(self.trash.error.clone(), |this, error| {
            this.child(notice_banner(theme::danger(), IconName::CircleAlert, error))
        });
        root = root.when_some(self.trash.notice.clone(), |this, notice| {
            this.child(notice_banner(
                theme::success(),
                IconName::CircleCheck,
                notice,
            ))
        });
        if let Some(_ids) = self.trash.delete_confirm.as_ref() {
            root = root.child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(10.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(theme::danger().opacity(0.45))
                    .bg(theme::danger().opacity(0.08))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.5))
                            .text_color(theme::danger())
                            .child("永久删除后无法恢复；本机文件会同步删除 payload。"),
                    )
                    .child(
                        Button::new("trash-delete-cancel")
                            .secondary()
                            .h(px(28.))
                            .px(px(10.))
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_delete_trash(cx)))
                            .label("取消"),
                    )
                    .child(
                        Button::new("trash-delete-confirm")
                            .primary()
                            .h(px(28.))
                            .px(px(10.))
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_delete_trash(cx)))
                            .label("确认永久删除"),
                    ),
            );
        }

        let mut list = v_flex()
            .id("trash-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(7.));
        for entry in &visible {
            let selected = self.trash.selected_ids.contains(&entry.id);
            let id = entry.id.clone();
            let title = if entry.kind == TrashKind::Note && !entry.remark.is_empty() {
                entry.remark.clone()
            } else {
                entry.original_path.clone()
            };
            list = list.child(
                h_flex()
                    .id(format!("trash-entry-{}", entry.id.as_str()))
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if selected {
                        theme::accent().opacity(0.55)
                    } else {
                        theme::hairline_soft()
                    })
                    .bg(theme::surface())
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_trash_selection(id.clone(), cx)
                    }))
                    .child(
                        div()
                            .id(format!("trash-select-{}", entry.id.as_str()))
                            .size(px(17.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(if selected {
                                theme::accent()
                            } else {
                                theme::hairline()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(selected, |this| {
                                this.child(theme::icon(IconName::Check, 11., theme::accent()))
                            })
                            .test_support(),
                    )
                    .child(icon_tile(
                        trash_kind_icon(entry.kind),
                        theme::text_muted(),
                        34.,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(4.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(12.5))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(5.))
                                            .bg(theme::surface_raised())
                                            .text_size(px(10.))
                                            .text_color(theme::text_muted())
                                            .child(trash_kind_label(entry.kind)),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(9.))
                                    .child(
                                        div()
                                            .font_family("monospace")
                                            .text_size(px(10.5))
                                            .text_color(theme::text_faint())
                                            .child(entry.original_path.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_faint())
                                            .child(
                                                entry
                                                    .source_node_id
                                                    .as_ref()
                                                    .map_or("本机".to_owned(), |node| {
                                                        format!("节点 · {}", node.as_str())
                                                    }),
                                            ),
                                    )
                                    .when(!entry.tags.is_empty(), |this| {
                                        this.child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(theme::text_faint())
                                                .child(entry.tags.join(" · ")),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        v_flex()
                            .items_end()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme::text_muted())
                                    .child(format_bytes(entry.size_bytes)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_faint())
                                    .child(format_time_ms(Some(entry.deleted_at))),
                            ),
                    )
                    .test_support(),
            );
        }
        if visible_empty {
            list = list.child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .py(px(48.))
                    .child(icon_tile(IconName::Trash, theme::text_faint(), 44.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme::text_body())
                            .child("回收站是空的"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child("删除的笔记、本机文件和远端元数据会出现在这里。"),
                    ),
            );
        }
        root = root.child(list);
        root = root.child(self.trash_policy_panel(cx));
        root.test_support().into_any_element()
    }

    fn trash_policy_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .w_full()
            .items_end()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface())
            .child(
                v_flex()
                    .w(px(110.))
                    .gap(px(5.))
                    .child(policy_caption("保留天数"))
                    .when_some(self.trash.retention_input.as_ref(), |this, input| {
                        this.child(Input::new(input).id("trash-retention-input").w_full())
                    }),
            )
            .child(
                v_flex()
                    .w(px(150.))
                    .gap(px(5.))
                    .child(policy_caption("容量上限 (GiB)"))
                    .when_some(self.trash.max_gb_input.as_ref(), |this, input| {
                        this.child(Input::new(input).id("trash-max-gb-input").w_full())
                    }),
            )
            .child(
                v_flex()
                    .w(px(120.))
                    .gap(px(5.))
                    .child(policy_caption("条数上限"))
                    .when_some(self.trash.max_entries_input.as_ref(), |this, input| {
                        this.child(Input::new(input).id("trash-max-entries-input").w_full())
                    }),
            )
            .child(
                Button::new("trash-auto-toggle")
                    .ghost()
                    .h(px(30.))
                    .px(px(9.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.trash.auto_purge = !this.trash.auto_purge;
                        cx.notify();
                    }))
                    .label(if self.trash.auto_purge {
                        "到期自动清理：开"
                    } else {
                        "到期自动清理：关"
                    }),
            )
            .child(div().flex_1())
            .child(
                Button::new("trash-enforce")
                    .ghost()
                    .h(px(30.))
                    .px(px(9.))
                    .on_click(cx.listener(|this, _, _, cx| this.enforce_trash_policy(cx)))
                    .label("执行策略"),
            )
            .child(
                Button::new("trash-policy-save")
                    .secondary()
                    .h(px(30.))
                    .px(px(11.))
                    .on_click(cx.listener(|this, _, window, cx| this.save_trash_policy(window, cx)))
                    .label("保存策略"),
            )
            .into_any_element()
    }
}

fn trash_filter_button(
    id: &str,
    label: &str,
    active: bool,
    listener: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    Button::new(id.to_owned())
        .when(active, |button| button.primary())
        .when(!active, |button| button.ghost())
        .h(px(28.))
        .px(px(8.))
        .rounded(px(7.))
        .on_click(listener)
        .label(label.to_owned())
        .into_any_element()
}

fn policy_caption(label: &'static str) -> AnyElement {
    div()
        .text_size(px(10.5))
        .text_color(theme::text_faint())
        .child(label)
        .into_any_element()
}

fn trash_kind_icon(kind: TrashKind) -> IconName {
    match kind {
        TrashKind::File => IconName::FileText,
        TrashKind::Directory => IconName::Folder,
        TrashKind::Note => IconName::FileText,
        TrashKind::Link => IconName::Link,
        TrashKind::Other => IconName::Archive,
    }
}

fn trash_kind_label(kind: TrashKind) -> &'static str {
    match kind {
        TrashKind::File => "文件",
        TrashKind::Directory => "目录",
        TrashKind::Note => "笔记",
        TrashKind::Link => "链接",
        TrashKind::Other => "其他",
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GiB", bytes as f64 / BYTES_PER_GIB)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn preview_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

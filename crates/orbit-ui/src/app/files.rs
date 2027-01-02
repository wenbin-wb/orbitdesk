//! 文件工作台：SFTP 目录浏览、上传/下载与内置文本编辑器。

use std::collections::BTreeSet;

use gpui_kit::{ClickEvent, KeyDownEvent, Modifiers, ScrollDelta, ScrollEvent};
use orbit_runtime::{FtpEntry, FtpEntryKind};

use super::diff::{
    DiffKind, DiffLimit, DiffResult, MergeResult, diff_lines, line_count, merge_lines,
};
use super::*;

const FILE_SPLIT_MIN_WINDOW_WIDTH: f32 = 1_120.0;
const FILE_LIST_ROW_HEIGHT: f32 = 32.0;
const FILE_LIST_WINDOW_ROWS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FilePaneSide {
    Left,
    Right,
}

impl FilePaneSide {
    const fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }

    const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

fn file_pane_anchor(pane: FilePaneSide, base: &str) -> String {
    match pane {
        FilePaneSide::Left => base.to_owned(),
        FilePaneSide::Right => format!("{base}-right"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FileKeyAction {
    None,
    SelectionChanged,
    Open(String),
    RequestDelete,
}

#[derive(Debug, Clone, Default)]
struct FileSelectionState {
    selected_paths: BTreeSet<String>,
    anchor_path: Option<String>,
    focused_path: Option<String>,
}

impl FileSelectionState {
    fn selected_count(&self) -> usize {
        self.selected_paths.len()
    }

    fn is_selected(&self, path: &str) -> bool {
        self.selected_paths.contains(path)
    }

    fn is_focused(&self, path: &str) -> bool {
        self.focused_path.as_deref() == Some(path)
    }

    fn clear(&mut self) {
        self.selected_paths.clear();
        self.anchor_path = None;
        self.focused_path = None;
    }

    fn reset_directory(&mut self) {
        self.clear();
    }

    fn retain_valid(&mut self, entries: &[SftpEntry]) {
        let valid = entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<BTreeSet<_>>();
        self.selected_paths
            .retain(|path| valid.contains(path.as_str()));
        if self
            .focused_path
            .as_deref()
            .is_none_or(|path| !valid.contains(path))
        {
            self.focused_path = self
                .selected_paths
                .iter()
                .next()
                .cloned()
                .or_else(|| entries.first().map(|entry| entry.path.clone()));
        }
        if self
            .anchor_path
            .as_deref()
            .is_none_or(|path| !valid.contains(path))
        {
            self.anchor_path = self.focused_path.clone();
        }
    }

    fn select_all(&mut self, entries: &[SftpEntry]) {
        self.selected_paths = entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect::<BTreeSet<_>>();
        self.anchor_path = entries.first().map(|entry| entry.path.clone());
        self.focused_path = entries.first().map(|entry| entry.path.clone());
    }

    fn selected_entries(&self, entries: &[SftpEntry]) -> Vec<SftpEntry> {
        entries
            .iter()
            .filter(|entry| self.selected_paths.contains(&entry.path))
            .cloned()
            .collect()
    }

    fn handle_click(
        &mut self,
        entries: &[SftpEntry],
        path: &str,
        modifiers: Modifiers,
        window_rows: usize,
    ) -> bool {
        let Some(index) = entries.iter().position(|entry| entry.path == path) else {
            return false;
        };
        let multi = modifiers.platform || modifiers.control;
        if modifiers.shift {
            let anchor_index = self
                .anchor_path
                .as_deref()
                .and_then(|anchor| entries.iter().position(|entry| entry.path == anchor))
                .or_else(|| {
                    self.focused_path
                        .as_deref()
                        .and_then(|focused| entries.iter().position(|entry| entry.path == focused))
                })
                .unwrap_or(index);
            if !multi {
                self.selected_paths.clear();
            }
            let (start, end) = if anchor_index <= index {
                (anchor_index, index)
            } else {
                (index, anchor_index)
            };
            for entry in &entries[start..=end] {
                self.selected_paths.insert(entry.path.clone());
            }
            self.focused_path = Some(path.to_owned());
            if self.anchor_path.is_none() {
                self.anchor_path = entries
                    .get(anchor_index)
                    .map(|entry| entry.path.clone())
                    .or_else(|| Some(path.to_owned()));
            }
            return true;
        }
        if multi {
            if !self.selected_paths.remove(path) {
                self.selected_paths.insert(path.to_owned());
            }
            self.anchor_path = Some(path.to_owned());
            self.focused_path = Some(path.to_owned());
            let _ = window_rows;
            return true;
        }
        self.selected_paths.clear();
        self.anchor_path = Some(path.to_owned());
        self.focused_path = Some(path.to_owned());
        false
    }

    fn handle_key(
        &mut self,
        entries: &[SftpEntry],
        key: &str,
        modifiers: Modifiers,
        window_rows: usize,
    ) -> FileKeyAction {
        let key = key.to_ascii_lowercase();
        let multi = modifiers.platform || modifiers.control;
        if multi && key == "a" {
            if modifiers.shift {
                self.clear();
            } else {
                self.select_all(entries);
            }
            return FileKeyAction::SelectionChanged;
        }
        if key == "escape" {
            self.clear();
            return FileKeyAction::SelectionChanged;
        }
        if entries.is_empty() {
            return FileKeyAction::None;
        }
        let current = self
            .focused_path
            .as_deref()
            .and_then(|path| entries.iter().position(|entry| entry.path == path));
        if matches!(key.as_str(), "enter" | "space" | " ") {
            let index = current.unwrap_or(0);
            let entry = &entries[index];
            self.focused_path = Some(entry.path.clone());
            if self.anchor_path.is_none() {
                self.anchor_path = Some(entry.path.clone());
            }
            if matches!(key.as_str(), "space" | " ") {
                if !self.selected_paths.remove(&entry.path) {
                    self.selected_paths.insert(entry.path.clone());
                }
                self.anchor_path = Some(entry.path.clone());
                return FileKeyAction::SelectionChanged;
            }
            return FileKeyAction::Open(entry.path.clone());
        }
        if matches!(key.as_str(), "delete" | "backspace") {
            return if self.selected_paths.is_empty() {
                FileKeyAction::None
            } else {
                FileKeyAction::RequestDelete
            };
        }
        let next = match key.as_str() {
            "up" => current
                .map(|index| index.saturating_sub(1))
                .unwrap_or(entries.len() - 1),
            "down" => current
                .map(|index| (index + 1).min(entries.len() - 1))
                .unwrap_or(0),
            "home" => 0,
            "end" => entries.len() - 1,
            "pageup" => current
                .map(|index| index.saturating_sub(window_rows.max(1)))
                .unwrap_or(0),
            "pagedown" => current
                .map(|index| (index + window_rows.max(1)).min(entries.len() - 1))
                .unwrap_or_else(|| (window_rows.max(1) - 1).min(entries.len() - 1)),
            _ => return FileKeyAction::None,
        };
        let next_path = entries[next].path.clone();
        let previous_focus = self.focused_path.clone();
        if modifiers.shift {
            let anchor = self
                .anchor_path
                .clone()
                .or_else(|| previous_focus.clone())
                .unwrap_or_else(|| next_path.clone());
            let anchor_index = entries
                .iter()
                .position(|entry| entry.path == anchor)
                .unwrap_or(next);
            if !multi {
                self.selected_paths.clear();
            }
            let (start, end) = if anchor_index <= next {
                (anchor_index, next)
            } else {
                (next, anchor_index)
            };
            for entry in &entries[start..=end] {
                self.selected_paths.insert(entry.path.clone());
            }
            self.anchor_path = Some(anchor);
        } else if !multi {
            self.selected_paths.clear();
            self.selected_paths.insert(next_path.clone());
            self.anchor_path = Some(next_path.clone());
        } else if self.anchor_path.is_none() {
            self.anchor_path = Some(next_path.clone());
        }
        self.focused_path = Some(next_path);
        FileKeyAction::SelectionChanged
    }
}

#[derive(Debug, Clone)]
struct FilePaneViewState {
    selection: FileSelectionState,
    window_start: usize,
    scroll_remainder: f32,
}

impl Default for FilePaneViewState {
    fn default() -> Self {
        Self {
            selection: FileSelectionState::default(),
            window_start: 0,
            scroll_remainder: 0.0,
        }
    }
}

impl FilePaneViewState {
    fn reset_directory(&mut self) {
        self.selection.reset_directory();
        self.window_start = 0;
        self.scroll_remainder = 0.0;
    }

    fn reconcile(&mut self, entries: &[SftpEntry], same_directory: bool) {
        if !same_directory {
            self.reset_directory();
            return;
        }
        self.selection.retain_valid(entries);
        if let Some(index) = self
            .selection
            .focused_path
            .as_deref()
            .and_then(|path| entries.iter().position(|entry| entry.path == path))
        {
            self.ensure_visible(index, FILE_LIST_WINDOW_ROWS);
        } else {
            self.clamp_window(entries.len(), FILE_LIST_WINDOW_ROWS);
        }
    }

    fn visible_range(&self, entry_count: usize) -> (usize, usize) {
        let max_start = entry_count.saturating_sub(FILE_LIST_WINDOW_ROWS);
        let start = self.window_start.min(max_start);
        let end = start.saturating_add(FILE_LIST_WINDOW_ROWS).min(entry_count);
        (start, end)
    }

    fn clamp_window(&mut self, entry_count: usize, window_rows: usize) {
        let max_start = entry_count.saturating_sub(window_rows.max(1));
        self.window_start = self.window_start.min(max_start);
        if entry_count <= window_rows.max(1) {
            self.scroll_remainder = 0.0;
        }
    }

    fn ensure_visible(&mut self, index: usize, window_rows: usize) {
        let rows = window_rows.max(1);
        if index < self.window_start {
            self.window_start = index;
        } else if index >= self.window_start.saturating_add(rows) {
            self.window_start = index.saturating_add(1).saturating_sub(rows);
        }
        self.scroll_remainder = 0.0;
    }

    fn scroll_by_rows(&mut self, entry_count: usize, delta_rows: isize) {
        let max_start = entry_count.saturating_sub(FILE_LIST_WINDOW_ROWS);
        let next = self.window_start as isize - delta_rows;
        self.window_start = next.clamp(0, max_start as isize) as usize;
    }
}

#[derive(Clone, Copy)]
struct FileRowContext<'a> {
    busy: Option<&'a str>,
    mono: &'a SharedString,
    protocol: MachineProtocol,
    pane: FilePaneSide,
    selected: bool,
    focused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileBatchKind {
    Copy,
    Move,
    Delete,
    Download,
}

impl FileBatchKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Copy => "批量复制",
            Self::Move => "批量移动",
            Self::Delete => "批量删除",
            Self::Download => "批量下载",
        }
    }

    const fn verb(self) -> &'static str {
        match self {
            Self::Copy => "复制",
            Self::Move => "移动",
            Self::Delete => "删除",
            Self::Download => "下载",
        }
    }
}

#[derive(Debug, Clone)]
struct FileBatchProgress {
    total: usize,
    completed: usize,
    failed: usize,
    current_index: usize,
    current_name: String,
    errors: Vec<String>,
    done: bool,
}

impl FileBatchProgress {
    fn new(total: usize) -> Self {
        Self {
            total,
            completed: 0,
            failed: 0,
            current_index: 0,
            current_name: String::new(),
            errors: Vec::new(),
            done: false,
        }
    }

    fn summary(&self, kind: FileBatchKind) -> String {
        format!(
            "{}完成 · 成功 {} · 失败 {}",
            kind.label(),
            self.completed,
            self.failed
        )
    }

    fn error_summary(&self, kind: FileBatchKind) -> Option<String> {
        if self.errors.is_empty() {
            return None;
        }
        let details = self
            .errors
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("；");
        let more = self.errors.len().saturating_sub(3);
        Some(if more > 0 {
            format!(
                "{}有 {} 项失败：{details}；另有 {more} 项",
                kind.label(),
                self.failed
            )
        } else {
            format!("{}有 {} 项失败：{details}", kind.label(), self.failed)
        })
    }
}

#[derive(Debug, Clone)]
struct FileBatchClipboard {
    id: u64,
    source_node_id: String,
    source_pane: FilePaneSide,
    source_directory: String,
    entries: Vec<SftpEntry>,
    mode: FileClipboardMode,
}

#[derive(Debug, Clone)]
struct FileBatchConfirm {
    pane: FilePaneSide,
    entries: Vec<SftpEntry>,
}

#[derive(Debug, Clone)]
struct FileBatchRefresh {
    pane: FilePaneSide,
    node_id: String,
    directory: String,
}

#[derive(Debug, Clone)]
struct FileBatchRun {
    id: u64,
    kind: FileBatchKind,
    source_pane: FilePaneSide,
    progress: Arc<Mutex<FileBatchProgress>>,
    refresh: Vec<FileBatchRefresh>,
    clear_clipboard: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileBatchTransferMode {
    Copy,
    Move,
}

#[derive(Debug, Clone)]
struct FileBatchTransferPlan {
    name: String,
    source_path: String,
    target_path: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Clone)]
enum FileBatchWork {
    Transfer {
        node_id: String,
        mode: FileBatchTransferMode,
        plans: Vec<FileBatchTransferPlan>,
    },
    Delete {
        node_id: String,
        protocol: MachineProtocol,
        entries: Vec<SftpEntry>,
    },
    Download {
        node_id: String,
        protocol: MachineProtocol,
        entries: Vec<SftpEntry>,
        local_parent: Option<PathBuf>,
    },
}

impl FileBatchWork {
    fn total(&self) -> usize {
        match self {
            Self::Transfer { plans, .. } => plans.len(),
            Self::Delete { entries, .. } | Self::Download { entries, .. } => entries.len(),
        }
    }
}

pub(super) struct FileWorkspaceState {
    active_pane: FilePaneSide,
    split_enabled: bool,
    secondary: Option<FileBrowser>,
    panes: [FilePaneViewState; 2],
    window_width: f32,
    focus_handle: Option<FocusHandle>,
    batch_clipboard: Option<FileBatchClipboard>,
    batch_confirm: Option<FileBatchConfirm>,
    batch_run: Option<FileBatchRun>,
    batch_prompt_pending: bool,
    next_batch_id: u64,
}

impl Default for FileWorkspaceState {
    fn default() -> Self {
        Self {
            active_pane: FilePaneSide::Left,
            split_enabled: false,
            secondary: None,
            panes: [FilePaneViewState::default(), FilePaneViewState::default()],
            window_width: 1_440.0,
            focus_handle: None,
            batch_clipboard: None,
            batch_confirm: None,
            batch_run: None,
            batch_prompt_pending: false,
            next_batch_id: 1,
        }
    }
}

impl FileWorkspaceState {
    pub(super) fn set_window_width(&mut self, width: f32) {
        if width.is_finite() {
            self.window_width = width.max(0.0);
        }
    }

    fn supports_split(&self) -> bool {
        self.window_width >= FILE_SPLIT_MIN_WINDOW_WIDTH
    }

    fn split_visible(&self) -> bool {
        self.split_enabled && self.supports_split() && self.secondary.is_some()
    }

    fn reset_for_browser(&mut self, focus_handle: FocusHandle) {
        let window_width = self.window_width;
        let next_batch_id = self.next_batch_id;
        *self = Self {
            window_width,
            focus_handle: Some(focus_handle),
            next_batch_id,
            ..Self::default()
        };
    }

    fn pane_state(&self, pane: FilePaneSide) -> &FilePaneViewState {
        &self.panes[pane.index()]
    }

    fn pane_state_mut(&mut self, pane: FilePaneSide) -> &mut FilePaneViewState {
        &mut self.panes[pane.index()]
    }

    fn batch_busy(&self) -> bool {
        self.batch_prompt_pending || self.batch_run.is_some()
    }

    fn next_batch_id(&mut self) -> u64 {
        let id = self.next_batch_id;
        self.next_batch_id = self.next_batch_id.saturating_add(1);
        id
    }
}

#[derive(Clone)]
pub(super) struct EditorMergeRemote {
    pub(super) content: String,
    pub(super) revision: FileRevision,
    pub(super) encoding: TextEncoding,
    pub(super) line_ending: LineEnding,
}

pub(super) struct EditorMergeState {
    pub(super) base: String,
    pub(super) local: String,
    pub(super) remote: Option<EditorMergeRemote>,
    pub(super) local_diff: DiffResult,
    pub(super) remote_diff: Option<DiffResult>,
    pub(super) merged: Option<MergeResult>,
    pub(super) loading_remote: bool,
    pub(super) error: Option<String>,
}

impl EditorMergeState {
    fn pending(base: String, local: String) -> Self {
        let local_diff = diff_lines(&base, &local);
        Self {
            base,
            local,
            remote: None,
            local_diff,
            remote_diff: None,
            merged: None,
            loading_remote: true,
            error: None,
        }
    }

    fn install_remote(&mut self, remote: EditorMergeRemote) {
        self.remote_diff = Some(diff_lines(&self.base, &remote.content));
        self.merged = Some(merge_lines(&self.base, &self.local, &remote.content));
        self.remote = Some(remote);
        self.loading_remote = false;
        self.error = None;
    }

    fn refresh_local(&mut self, local: String) {
        self.local_diff = diff_lines(&self.base, &local);
        if let Some(remote) = self.remote.as_ref() {
            self.remote_diff = Some(diff_lines(&self.base, &remote.content));
            self.merged = Some(merge_lines(&self.base, &local, &remote.content));
        }
        self.local = local;
    }
}

pub(super) struct EditorDiffCache {
    pub(super) original: String,
    pub(super) current: String,
    pub(super) result: DiffResult,
}

pub(super) struct GoToLineState {
    pub(super) input: Entity<InputState>,
    pub(super) error: Option<String>,
}

impl OrbitShell {
    fn file_browser_for_side(&self, pane: FilePaneSide) -> Option<&FileBrowser> {
        if self.file_workspace.active_pane == pane {
            self.file_browser.as_ref()
        } else {
            self.file_workspace.secondary.as_ref()
        }
    }

    fn file_browser_for_side_mut(&mut self, pane: FilePaneSide) -> Option<&mut FileBrowser> {
        if self.file_workspace.active_pane == pane {
            self.file_browser.as_mut()
        } else {
            self.file_workspace.secondary.as_mut()
        }
    }

    fn secondary_file_browser(&self, source: &FileBrowser) -> FileBrowser {
        FileBrowser {
            node_id: source.node_id.clone(),
            node_name: source.node_name.clone(),
            protocol: source.protocol,
            path: source.path.clone(),
            parent: source.parent.clone(),
            entries: Vec::new(),
            loading: true,
            error: None,
            status: None,
            busy: None,
            uploads: Vec::new(),
            next_upload_id: 1,
            active_upload: None,
            file_action: None,
            clipboard: None,
            sort: source.sort,
            bookmarks: source.bookmarks.clone(),
            recent_directories: source.recent_directories.clone(),
            navigation_loaded: source.navigation_loaded,
        }
    }

    fn active_file_pane_busy(&self) -> bool {
        self.file_workspace.batch_busy()
            || self.file_browser.as_ref().is_some_and(|browser| {
                browser.loading
                    || browser.file_action.is_some()
                    || browser.active_upload.is_some()
                    || browser.busy.is_some()
            })
    }

    fn file_pane_can_switch(&self, pane: FilePaneSide) -> bool {
        if self.file_workspace.active_pane == pane {
            return true;
        }
        if self.file_workspace.secondary.is_none() || self.active_file_pane_busy() {
            return false;
        }
        if !self.file_workspace.supports_split() {
            return self.file_workspace.active_pane == FilePaneSide::Right
                && pane == FilePaneSide::Left;
        }
        true
    }

    fn activate_file_pane(&mut self, pane: FilePaneSide, cx: &mut Context<Self>) -> bool {
        if self.file_workspace.active_pane == pane {
            return true;
        }
        if !self.file_pane_can_switch(pane) {
            if let Some(browser) = self.file_browser.as_mut() {
                browser.status = Some("当前窗格正在执行操作，完成后再切换".to_owned());
            }
            cx.notify();
            return false;
        }
        std::mem::swap(&mut self.file_browser, &mut self.file_workspace.secondary);
        self.file_workspace.active_pane = pane;
        if !self.file_workspace.supports_split() {
            if pane != FilePaneSide::Left {
                return false;
            }
            self.file_workspace.split_enabled = false;
            self.file_workspace.panes[FilePaneSide::Right.index()].reset_directory();
            if let Some(browser) = self.file_browser.as_mut() {
                browser.status = Some("窗口较窄，已折叠第二栏".to_owned());
            }
            self.file_workspace.secondary = None;
        }
        cx.notify();
        true
    }

    fn toggle_file_split(&mut self, cx: &mut Context<Self>) {
        if self.file_browser.is_none() {
            return;
        }
        if self.file_workspace.split_enabled {
            if self.active_file_pane_busy() {
                if let Some(browser) = self.file_browser.as_mut() {
                    browser.status = Some("当前窗格正在执行操作，完成后再折叠双栏".to_owned());
                }
                cx.notify();
                return;
            }
            if self.file_workspace.active_pane == FilePaneSide::Right {
                std::mem::swap(&mut self.file_browser, &mut self.file_workspace.secondary);
            }
            self.file_workspace.secondary = None;
            self.file_workspace.split_enabled = false;
            self.file_workspace.active_pane = FilePaneSide::Left;
            self.file_workspace.panes[FilePaneSide::Right.index()].reset_directory();
            if let Some(browser) = self.file_browser.as_mut() {
                browser.status = Some("已折叠第二文件栏".to_owned());
            }
            cx.notify();
            return;
        }
        if !self.file_workspace.supports_split() {
            if let Some(browser) = self.file_browser.as_mut() {
                browser.status = Some(format!(
                    "窗口宽度不足 {} px，已禁用双栏以避免重叠",
                    FILE_SPLIT_MIN_WINDOW_WIDTH as i32
                ));
            }
            cx.notify();
            return;
        }
        if self.file_workspace.active_pane != FilePaneSide::Left {
            return;
        }
        let Some(source) = self.file_browser.as_ref() else {
            return;
        };
        let node_id = source.node_id.clone();
        let start_path = if source.path.is_empty() {
            ".".to_owned()
        } else {
            source.path.clone()
        };
        let secondary = self.secondary_file_browser(source);
        self.file_workspace.panes[FilePaneSide::Right.index()].reset_directory();
        self.file_workspace.secondary = Some(secondary);
        self.file_workspace.split_enabled = true;
        if let Some(browser) = self.file_browser.as_mut() {
            browser.status = Some("已开启双栏浏览 · 右侧可独立导航".to_owned());
        }
        self.load_files_directory_for_side(FilePaneSide::Right, node_id, start_path, cx);
        cx.notify();
    }

    pub(super) fn open_files_for_selected(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
        if !node.supports_files() {
            self.model.activity = format!(
                "{} 使用 {}，不支持文件工作台；请在终端中进行 Telnet 文本交互",
                node.name,
                node.protocol.label()
            );
            cx.notify();
            return;
        }
        if !node.is_online() {
            self.model.activity = format!(
                "{} 当前离线，无法浏览 {} 文件",
                node.name,
                node.protocol.label()
            );
            cx.notify();
            return;
        }
        if self
            .file_tools_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.node_id != node.id)
        {
            self.file_tools_dialog = None;
        }
        if !self.is_runtime_open() {
            return;
        }
        if let Some(browser) = self.file_browser.as_ref()
            && browser.node_id == node.id
            && browser.protocol == node.protocol
            && !browser.loading
            && browser.error.is_none()
            && !browser.path.is_empty()
        {
            if self.file_workspace.focus_handle.is_none() {
                self.file_workspace.focus_handle = Some(cx.focus_handle());
            }
            return;
        }
        if let Some(previous) = self.file_browser.as_ref()
            && previous.node_id != node.id
        {
            for task in &previous.uploads {
                if matches!(
                    task.status,
                    UploadTaskStatus::Uploading | UploadTaskStatus::Queued
                ) {
                    task.cancel.cancel();
                }
            }
        }
        if self
            .file_editor
            .as_ref()
            .is_some_and(|editor| editor.node_id != node.id)
        {
            self.file_editor = None;
        }
        if self
            .hex_viewer
            .as_ref()
            .is_some_and(|viewer| viewer.node_id != node.id)
        {
            self.hex_viewer = None;
        }
        self.file_workspace.reset_for_browser(cx.focus_handle());
        self.file_browser = Some(FileBrowser {
            node_id: node.id.clone(),
            node_name: node.name.clone(),
            protocol: node.protocol,
            path: String::new(),
            parent: None,
            entries: Vec::new(),
            loading: true,
            error: None,
            status: None,
            busy: None,
            uploads: Vec::new(),
            next_upload_id: 1,
            active_upload: None,
            file_action: None,
            clipboard: None,
            sort: FileSort::Name,
            bookmarks: Vec::new(),
            recent_directories: Vec::new(),
            navigation_loaded: false,
        });
        self.model.activity = format!("正在读取 {} 的文件目录…", node.name);
        self.load_files_directory(node.id.clone(), ".".to_owned(), cx);
        self.load_file_navigation(node.id, cx);
        cx.notify();
    }

    pub(super) fn load_files_directory(
        &mut self,
        node_id: String,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let pane = self.file_workspace.active_pane;
        self.load_files_directory_for_side(pane, node_id, path, cx);
    }

    fn load_files_directory_for_side(
        &mut self,
        pane: FilePaneSide,
        node_id: String,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self
            .file_browser_for_side_mut(pane)
            .filter(|browser| browser.node_id == node_id)
        else {
            return;
        };
        let protocol = browser.protocol;
        browser.loading = true;
        browser.error = None;
        browser.status = None;
        let task_node_id = node_id.clone();
        let expected_id = node_id;
        let task_path = path;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            match protocol {
                MachineProtocol::Ftp | MachineProtocol::Ftps => runtime
                    .list_ftp_directory_blocking(&task_node_id, Some(&task_path))
                    .map(|listing| {
                        let entries = listing
                            .entries
                            .into_iter()
                            .map(|entry| ftp_entry_to_ui(&listing.path, entry))
                            .collect();
                        (listing.path, listing.parent, entries)
                    }),
                MachineProtocol::Ssh => runtime
                    .list_sftp_directory_blocking(&task_node_id, &task_path)
                    .map(|directory| (directory.path, directory.parent, directory.entries)),
                MachineProtocol::Telnet => Err(RuntimeError::InvalidArgument(
                    "Telnet 不支持文件工作台".to_owned(),
                )),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let mut persist_node = None;
            let _ = this.update(cx, |this, cx| {
                let Some(old_path) = this
                    .file_browser_for_side(pane)
                    .filter(|browser| browser.node_id == expected_id)
                    .map(|browser| browser.path.clone())
                else {
                    return;
                };
                let is_active = this.file_workspace.active_pane == pane;
                match result {
                    Ok(directory) => {
                        let mut entries = directory.2;
                        let sort = this
                            .file_browser_for_side(pane)
                            .map(|browser| browser.sort)
                            .unwrap_or(FileSort::Name);
                        sort_file_entries(&mut entries, sort);
                        let new_path = directory.0;
                        let parent = directory.1;
                        let same_directory = !old_path.is_empty() && old_path == new_path;
                        this.file_workspace
                            .pane_state_mut(pane)
                            .reconcile(&entries, same_directory);
                        let mut activity = None;
                        if let Some(browser) = this.file_browser_for_side_mut(pane) {
                            browser.loading = false;
                            browser.path = new_path;
                            browser.parent = parent;
                            browser.entries = entries;
                            browser.error = None;
                            if browser.navigation_loaded
                                && remember_recent_directory(
                                    &mut browser.recent_directories,
                                    &browser.path,
                                )
                            {
                                persist_node = Some(expected_id.clone());
                            }
                            if is_active {
                                activity = Some(format!(
                                    "{} · {} · {} 项",
                                    browser.node_name,
                                    browser.path,
                                    browser.entries.len()
                                ));
                            }
                        }
                        if let Some(activity) = activity {
                            this.model.activity = activity;
                        }
                    }
                    Err(error) => {
                        let message = format!("无法读取目录 ({}): {error}", error.code());
                        let mut node_name = None;
                        if let Some(browser) = this.file_browser_for_side_mut(pane) {
                            browser.loading = false;
                            browser.error = Some(message.clone());
                            node_name = Some(browser.node_name.clone());
                        }
                        if is_active && let Some(node_name) = node_name {
                            this.model.activity = format!("{node_name} 文件浏览失败: {message}");
                        }
                    }
                }
                cx.notify();
            });
            let _ = this.update(cx, |this, cx| {
                if this.file_workspace.active_pane == pane {
                    this.start_next_upload(cx);
                }
            });
            if let Some(node_id) = persist_node {
                let _ = this.update(cx, |this, cx| {
                    this.persist_file_navigation_for_side(pane, node_id, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn refresh_files(&mut self, cx: &mut Context<Self>) {
        let pane = self.file_workspace.active_pane;
        self.refresh_files_for_side(pane, cx);
    }

    pub(super) fn refresh_files_for_side(&mut self, pane: FilePaneSide, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser_for_side(pane) else {
            return;
        };
        let node_id = browser.node_id.clone();
        let path = if browser.path.is_empty() {
            ".".to_owned()
        } else {
            browser.path.clone()
        };
        self.load_files_directory_for_side(pane, node_id, path, cx);
    }

    pub(super) fn cycle_file_sort_for_side(&mut self, pane: FilePaneSide, cx: &mut Context<Self>) {
        let is_active = self.file_workspace.active_pane == pane;
        let Some((sort, entries)) = self.file_browser_for_side_mut(pane).map(|browser| {
            browser.sort = browser.sort.next();
            sort_file_entries(&mut browser.entries, browser.sort);
            browser.status = Some(format!("文件已按{}排序", browser.sort.label()));
            (browser.sort, browser.entries.clone())
        }) else {
            return;
        };
        self.file_workspace
            .pane_state_mut(pane)
            .reconcile(&entries, true);
        if is_active {
            self.model.activity = format!("文件已按{}排序", sort.label());
        }
        cx.notify();
    }

    fn focus_file_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus_handle) = self.file_workspace.focus_handle.clone() {
            focus_handle.focus(window, cx);
        }
    }

    fn handle_file_list_scroll(
        &mut self,
        pane: FilePaneSide,
        event: &ScrollEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(entry_count) = self
            .file_browser_for_side(pane)
            .map(|browser| browser.entries.len())
        else {
            return;
        };
        let pixels = match event.delta {
            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
            ScrollDelta::Lines(delta) => delta.y * FILE_LIST_ROW_HEIGHT,
        };
        if pixels == 0.0 || entry_count <= FILE_LIST_WINDOW_ROWS {
            return;
        }
        let pane_state = self.file_workspace.pane_state_mut(pane);
        let total = pane_state.scroll_remainder + pixels;
        let delta_rows = (total / FILE_LIST_ROW_HEIGHT).trunc() as isize;
        if delta_rows == 0 {
            pane_state.scroll_remainder = total;
            return;
        }
        pane_state.scroll_remainder = total - delta_rows as f32 * FILE_LIST_ROW_HEIGHT;
        let before = pane_state.window_start;
        pane_state.scroll_by_rows(entry_count, delta_rows);
        if pane_state.window_start == before {
            pane_state.scroll_remainder = 0.0;
        }
        cx.notify();
    }

    fn handle_file_list_key(
        &mut self,
        pane: FilePaneSide,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.activate_file_pane(pane, cx) {
            return true;
        }
        self.focus_file_list(window, cx);
        let key = if event.keystroke.key == " " {
            "space"
        } else {
            event.keystroke.key.as_str()
        };
        let modifiers = event.keystroke.modifiers;
        let action = {
            let Some(browser) = self.file_browser.as_ref() else {
                return false;
            };
            let pane_state = &mut self.file_workspace.panes[pane.index()];
            pane_state
                .selection
                .handle_key(&browser.entries, key, modifiers, FILE_LIST_WINDOW_ROWS)
        };
        if action == FileKeyAction::None {
            return false;
        }
        if let Some(focused_index) = self.file_browser.as_ref().and_then(|browser| {
            let focused = self.file_workspace.panes[pane.index()]
                .selection
                .focused_path
                .as_deref()?;
            browser
                .entries
                .iter()
                .position(|entry| entry.path == focused)
        }) {
            self.file_workspace
                .pane_state_mut(pane)
                .ensure_visible(focused_index, FILE_LIST_WINDOW_ROWS);
        }
        match action {
            FileKeyAction::SelectionChanged => {
                cx.notify();
                true
            }
            FileKeyAction::Open(path) => {
                if self.file_workspace.batch_busy() {
                    if let Some(browser) = self.file_browser.as_mut() {
                        browser.status = Some("批量操作进行中，完成后再打开文件".to_owned());
                    }
                    cx.notify();
                    return true;
                }
                let entry = self.file_browser.as_ref().and_then(|browser| {
                    browser
                        .entries
                        .iter()
                        .find(|entry| entry.path == path)
                        .cloned()
                });
                if let Some(entry) = entry {
                    self.handle_file_entry(entry, window, cx);
                }
                true
            }
            FileKeyAction::RequestDelete => {
                self.request_batch_delete_file_selection(pane, cx);
                true
            }
            FileKeyAction::None => false,
        }
    }

    fn handle_file_entry_click(
        &mut self,
        pane: FilePaneSide,
        entry: SftpEntry,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.activate_file_pane(pane, cx) {
            return;
        }
        self.focus_file_list(window, cx);
        let modifiers = event.modifiers();
        let selecting = modifiers.platform || modifiers.control || modifiers.shift;
        let changed = {
            let Some(browser) = self.file_browser.as_ref() else {
                return;
            };
            let pane_state = &mut self.file_workspace.panes[pane.index()];
            pane_state.selection.handle_click(
                &browser.entries,
                &entry.path,
                modifiers,
                FILE_LIST_WINDOW_ROWS,
            )
        };
        if selecting {
            if changed
                && let Some(index) = self.file_browser.as_ref().and_then(|browser| {
                    browser
                        .entries
                        .iter()
                        .position(|candidate| candidate.path == entry.path)
                })
            {
                self.file_workspace
                    .pane_state_mut(pane)
                    .ensure_visible(index, FILE_LIST_WINDOW_ROWS);
            }
            cx.notify();
            return;
        }
        if self.file_workspace.batch_busy() {
            if let Some(browser) = self.file_browser.as_mut() {
                browser.status = Some("批量操作进行中，完成后再打开文件".to_owned());
            }
            cx.notify();
            return;
        }
        self.handle_file_entry(entry, window, cx);
    }

    fn selected_file_entries(&self, pane: FilePaneSide) -> Vec<SftpEntry> {
        let Some(browser) = self.file_browser_for_side(pane) else {
            return Vec::new();
        };
        self.file_workspace
            .pane_state(pane)
            .selection
            .selected_entries(&browser.entries)
    }

    pub(super) fn select_all_file_entries(&mut self, pane: FilePaneSide, cx: &mut Context<Self>) {
        let Some(entries) = self
            .file_browser_for_side(pane)
            .map(|browser| browser.entries.clone())
        else {
            return;
        };
        self.file_workspace
            .pane_state_mut(pane)
            .selection
            .select_all(&entries);
        self.file_workspace.pane_state_mut(pane).window_start = 0;
        self.file_workspace.pane_state_mut(pane).scroll_remainder = 0.0;
        self.file_workspace.batch_confirm = None;
        cx.notify();
    }

    pub(super) fn clear_file_selection(&mut self, pane: FilePaneSide, cx: &mut Context<Self>) {
        self.file_workspace.pane_state_mut(pane).selection.clear();
        if self
            .file_workspace
            .batch_confirm
            .as_ref()
            .is_some_and(|confirm| confirm.pane == pane)
        {
            self.file_workspace.batch_confirm = None;
        }
        cx.notify();
    }

    pub(super) fn request_batch_delete_file_selection(
        &mut self,
        pane: FilePaneSide,
        cx: &mut Context<Self>,
    ) {
        if !self.activate_file_pane(pane, cx) {
            return;
        }
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading
            || browser.file_action.is_some()
            || browser.active_upload.is_some()
            || self.file_workspace.batch_busy()
        {
            return;
        }
        let entries = self.selected_file_entries(pane);
        if entries.is_empty() {
            return;
        }
        self.file_workspace.batch_confirm = Some(FileBatchConfirm { pane, entries });
        if let Some(browser) = self.file_browser.as_mut() {
            browser.error = None;
            browser.status = Some(format!(
                "等待确认批量删除 {} 项（仅删除文件与空目录）",
                self.file_workspace
                    .batch_confirm
                    .as_ref()
                    .map(|confirm| confirm.entries.len())
                    .unwrap_or(0)
            ));
        }
        cx.notify();
    }

    pub(super) fn cancel_batch_delete_file_selection(&mut self, cx: &mut Context<Self>) {
        self.file_workspace.batch_confirm = None;
        cx.notify();
    }

    pub(super) fn set_batch_clipboard_from_selection(
        &mut self,
        pane: FilePaneSide,
        mode: FileClipboardMode,
        cx: &mut Context<Self>,
    ) {
        if !self.activate_file_pane(pane, cx) {
            return;
        }
        let selected_paths = self
            .file_workspace
            .pane_state(pane)
            .selection
            .selected_paths
            .clone();
        let batch_id = self.file_workspace.next_batch_id();
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.protocol != MachineProtocol::Ssh {
            browser.error = Some("FTP/FTPS 不支持批量复制与移动".to_owned());
            browser.status = None;
            cx.notify();
            return;
        }
        if browser.loading
            || browser.file_action.is_some()
            || browser.active_upload.is_some()
            || self.file_workspace.batch_busy()
        {
            return;
        }
        let entries = browser
            .entries
            .iter()
            .filter(|entry| selected_paths.contains(&entry.path))
            .cloned()
            .collect::<Vec<_>>();
        if entries.is_empty() {
            return;
        }
        if entries.iter().any(|entry| entry.is_symlink) {
            browser.error = Some("所选项目包含符号链接，已拒绝批量复制/移动".to_owned());
            browser.status = None;
            cx.notify();
            return;
        }
        let directory = browser.path.clone();
        let node_id = browser.node_id.clone();
        let verb = match mode {
            FileClipboardMode::Copy => "复制",
            FileClipboardMode::Cut => "剪切",
        };
        browser.error = None;
        browser.status = Some(format!(
            "已{verb} {} 项，进入目标目录后批量粘贴或使用跨栏操作",
            entries.len()
        ));
        let message = browser.status.clone().unwrap_or_default();
        self.model.activity = message;
        self.file_workspace.batch_clipboard = Some(FileBatchClipboard {
            id: batch_id,
            source_node_id: node_id,
            source_pane: pane,
            source_directory: directory,
            entries,
            mode,
        });
        cx.notify();
    }

    pub(super) fn clear_batch_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.file_workspace.batch_busy() {
            return;
        }
        self.file_workspace.batch_clipboard = None;
        cx.notify();
    }

    pub(super) fn confirm_batch_delete_file_selection(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.file_workspace.batch_confirm.take() else {
            return;
        };
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        if confirm.pane != self.file_workspace.active_pane
            || self.file_workspace.batch_busy()
            || self.file_browser.is_none()
        {
            return;
        }
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || browser.file_action.is_some() || browser.active_upload.is_some() {
            self.file_workspace.batch_confirm = Some(confirm);
            return;
        }
        let node_id = browser.node_id.clone();
        let protocol = browser.protocol;
        let directory = browser.path.clone();
        let refresh = vec![FileBatchRefresh {
            pane: confirm.pane,
            node_id: node_id.clone(),
            directory,
        }];
        let entries = confirm.entries;
        self.start_file_batch_worker(
            confirm.pane,
            FileBatchKind::Delete,
            FileBatchWork::Delete {
                node_id,
                protocol,
                entries,
            },
            refresh,
            None,
            runtime,
            cx,
        );
    }

    pub(super) fn start_batch_download_from_selection(
        &mut self,
        pane: FilePaneSide,
        cx: &mut Context<Self>,
    ) {
        if !self.activate_file_pane(pane, cx) {
            return;
        }
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading
            || browser.file_action.is_some()
            || browser.active_upload.is_some()
            || self.file_workspace.batch_busy()
        {
            return;
        }
        let entries = self.selected_file_entries(pane);
        if entries.is_empty() {
            return;
        }
        let node_id = browser.node_id.clone();
        let protocol = browser.protocol;
        let requires_local_parent =
            protocol == MachineProtocol::Ssh && entries.iter().any(|entry| entry.is_dir);
        if !requires_local_parent {
            self.begin_batch_download(pane, node_id, protocol, entries, None, cx);
            return;
        }
        self.file_workspace.batch_prompt_pending = true;
        if let Some(browser) = self.file_browser.as_mut() {
            browser.status = Some("选择批量下载目录的本地保存位置…".to_owned());
        }
        cx.notify();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择批量下载目录的本地保存位置".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let local_parent = match result {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.file_workspace.batch_prompt_pending = false;
                if let Some(parent) = local_parent {
                    this.begin_batch_download(pane, node_id, protocol, entries, Some(parent), cx);
                } else {
                    if let Some(browser) = this.file_browser.as_mut() {
                        browser.status = Some("已取消批量下载".to_owned());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn begin_batch_download(
        &mut self,
        pane: FilePaneSide,
        node_id: String,
        protocol: MachineProtocol,
        entries: Vec<SftpEntry>,
        local_parent: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        self.start_file_batch_worker(
            pane,
            FileBatchKind::Download,
            FileBatchWork::Download {
                node_id,
                protocol,
                entries,
                local_parent,
            },
            Vec::new(),
            None,
            runtime,
            cx,
        );
    }

    pub(super) fn paste_file_batch_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(clipboard) = self.file_workspace.batch_clipboard.clone() else {
            return;
        };
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.node_id != clipboard.source_node_id || self.file_workspace.batch_busy() {
            return;
        }
        if browser.loading
            || browser.file_action.is_some()
            || browser.active_upload.is_some()
            || browser.protocol != MachineProtocol::Ssh
        {
            if let Some(browser) = self.file_browser.as_mut() {
                browser.error = Some("目标目录未就绪或不支持批量复制/移动".to_owned());
                browser.status = None;
            }
            cx.notify();
            return;
        }
        let target_pane = self.file_workspace.active_pane;
        let target_directory = browser.path.clone();
        let target_entries = browser.entries.clone();
        let clear_clipboard = (clipboard.mode == FileClipboardMode::Cut).then_some(clipboard.id);
        self.begin_batch_transfer(
            clipboard.mode,
            clipboard.entries,
            clipboard.source_pane,
            clipboard.source_directory,
            target_pane,
            target_directory,
            target_entries,
            clipboard.source_node_id,
            clear_clipboard,
            cx,
        );
    }

    pub(super) fn start_batch_transfer_to_other_pane(
        &mut self,
        source_pane: FilePaneSide,
        mode: FileClipboardMode,
        cx: &mut Context<Self>,
    ) {
        if !self.activate_file_pane(source_pane, cx) {
            return;
        }
        if !self.file_workspace.split_visible() {
            if let Some(browser) = self.file_browser.as_mut() {
                browser.error = Some("双栏未开启，无法执行跨栏批量传输".to_owned());
                browser.status = None;
            }
            cx.notify();
            return;
        }
        let target_pane = source_pane.opposite();
        let Some(source_browser) = self.file_browser_for_side(source_pane) else {
            return;
        };
        let Some(target_browser) = self.file_browser_for_side(target_pane) else {
            return;
        };
        if source_browser.loading
            || source_browser.file_action.is_some()
            || source_browser.active_upload.is_some()
            || target_browser.loading
            || target_browser.error.is_some()
            || self.file_workspace.batch_busy()
        {
            if let Some(browser) = self.file_browser.as_mut() {
                browser.status = Some("目标窗格正在加载或繁忙，暂不能跨栏传输".to_owned());
            }
            cx.notify();
            return;
        }
        if source_browser.protocol != MachineProtocol::Ssh
            || target_browser.protocol != MachineProtocol::Ssh
        {
            if let Some(browser) = self.file_browser.as_mut() {
                browser.error = Some("FTP/FTPS 不支持跨栏复制或移动".to_owned());
                browser.status = None;
            }
            cx.notify();
            return;
        }
        let entries = self.selected_file_entries(source_pane);
        if entries.is_empty() {
            return;
        }
        let source_directory = source_browser.path.clone();
        let target_directory = target_browser.path.clone();
        let target_entries = target_browser.entries.clone();
        let node_id = source_browser.node_id.clone();
        self.begin_batch_transfer(
            mode,
            entries,
            source_pane,
            source_directory,
            target_pane,
            target_directory,
            target_entries,
            node_id,
            None,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_batch_transfer(
        &mut self,
        clipboard_mode: FileClipboardMode,
        entries: Vec<SftpEntry>,
        source_pane: FilePaneSide,
        source_directory: String,
        target_pane: FilePaneSide,
        target_directory: String,
        target_entries: Vec<SftpEntry>,
        node_id: String,
        clear_clipboard: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        if entries.iter().any(|entry| entry.is_symlink) {
            if let Some(browser) = self.file_browser.as_mut() {
                browser.error = Some("所选项目包含符号链接，已拒绝批量复制/移动".to_owned());
                browser.status = None;
            }
            cx.notify();
            return;
        }
        let mode = match clipboard_mode {
            FileClipboardMode::Copy => FileBatchTransferMode::Copy,
            FileClipboardMode::Cut => FileBatchTransferMode::Move,
        };
        let plans = plan_file_batch_transfer(
            mode,
            &entries,
            &source_directory,
            &target_directory,
            &target_entries,
        );
        let kind = match mode {
            FileBatchTransferMode::Copy => FileBatchKind::Copy,
            FileBatchTransferMode::Move => FileBatchKind::Move,
        };
        let mut refresh = vec![FileBatchRefresh {
            pane: target_pane,
            node_id: node_id.clone(),
            directory: target_directory,
        }];
        if mode == FileBatchTransferMode::Move {
            refresh.push(FileBatchRefresh {
                pane: source_pane,
                node_id: node_id.clone(),
                directory: source_directory,
            });
        }
        self.start_file_batch_worker(
            source_pane,
            kind,
            FileBatchWork::Transfer {
                node_id,
                mode,
                plans,
            },
            refresh,
            clear_clipboard,
            runtime,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn start_file_batch_worker(
        &mut self,
        source_pane: FilePaneSide,
        kind: FileBatchKind,
        work: FileBatchWork,
        refresh: Vec<FileBatchRefresh>,
        clear_clipboard: Option<u64>,
        runtime: NativeRuntime,
        cx: &mut Context<Self>,
    ) {
        if self.file_workspace.batch_busy() {
            return;
        }
        let total = work.total();
        if total == 0 {
            return;
        }
        let progress = Arc::new(Mutex::new(FileBatchProgress::new(total)));
        let run_id = self.file_workspace.next_batch_id();
        self.file_workspace.batch_run = Some(FileBatchRun {
            id: run_id,
            kind,
            source_pane,
            progress: Arc::clone(&progress),
            refresh,
            clear_clipboard,
        });
        self.file_workspace.batch_confirm = None;
        if let Some(browser) = self.file_browser.as_mut() {
            browser.error = None;
            browser.status = Some(format!("准备{}…", kind.label()));
        }
        self.model.activity = format!("准备{}…", kind.label());
        cx.notify();

        let worker_progress = Arc::clone(&progress);
        let task = cx.background_executor().spawn(async move {
            execute_file_batch_work(&runtime, work, &worker_progress);
        });
        cx.spawn(async move |this, cx| {
            let _ = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_file_batch(run_id, cx);
            });
        })
        .detach();

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let active = this.update(cx, |this, cx| {
                    let Some(run) = this
                        .file_workspace
                        .batch_run
                        .as_ref()
                        .filter(|run| run.id == run_id)
                    else {
                        return false;
                    };
                    let status = run.progress.lock().ok().map(|progress| {
                        if progress.done {
                            progress.summary(run.kind)
                        } else {
                            format!(
                                "{} {}/{} · {}",
                                run.kind.label(),
                                progress.current_index.min(progress.total),
                                progress.total,
                                if progress.current_name.is_empty() {
                                    "准备中"
                                } else {
                                    progress.current_name.as_str()
                                }
                            )
                        }
                    });
                    if let Some(status) = status
                        && let Some(browser) = this.file_browser.as_mut()
                    {
                        browser.status = Some(status);
                    }
                    cx.notify();
                    true
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn finish_file_batch(&mut self, run_id: u64, cx: &mut Context<Self>) {
        let Some(run) = self
            .file_workspace
            .batch_run
            .take_if(|run| run.id == run_id)
        else {
            return;
        };
        let progress = run
            .progress
            .lock()
            .map(|progress| progress.clone())
            .unwrap_or_else(|_| FileBatchProgress::new(0));
        let summary = progress.summary(run.kind);
        let error_summary = progress.error_summary(run.kind);
        if run.clear_clipboard.is_some()
            && progress.failed == 0
            && self
                .file_workspace
                .batch_clipboard
                .as_ref()
                .is_some_and(|clipboard| Some(clipboard.id) == run.clear_clipboard)
        {
            self.file_workspace.batch_clipboard = None;
        }
        let refresh = run.refresh;
        let source_pane = run.source_pane;
        for item in refresh {
            let matches = self
                .file_browser_for_side(item.pane)
                .is_some_and(|browser| browser.node_id == item.node_id);
            if matches {
                self.load_files_directory_for_side(
                    item.pane,
                    item.node_id.clone(),
                    item.directory.clone(),
                    cx,
                );
            }
        }
        let message = error_summary.clone().unwrap_or_else(|| summary.clone());
        if let Some(browser) = self.file_browser.as_mut() {
            browser.status = Some(summary.clone());
            browser.error = error_summary;
        }
        if self.file_workspace.active_pane == source_pane {
            self.model.activity = message;
        }
        cx.notify();
    }

    fn load_file_navigation(&mut self, node_id: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let task_node = node_id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.file_navigation_blocking(&task_node) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(browser) = this.file_browser.as_mut() else {
                    return;
                };
                if browser.node_id != node_id {
                    return;
                }
                browser.navigation_loaded = true;
                match result {
                    Ok(state) => {
                        browser.bookmarks = state.bookmarks;
                        browser.recent_directories = state.recent;
                        let current = browser.path.clone();
                        if !current.is_empty()
                            && remember_recent_directory(&mut browser.recent_directories, &current)
                        {
                            this.persist_file_navigation(node_id, cx);
                        }
                    }
                    Err(error) => {
                        browser.error =
                            Some(format!("无法读取目录收藏 ({}): {error}", error.code()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn persist_file_navigation(&mut self, node_id: String, cx: &mut Context<Self>) {
        let pane = self.file_workspace.active_pane;
        self.persist_file_navigation_for_side(pane, node_id, cx);
    }

    fn persist_file_navigation_for_side(
        &mut self,
        pane: FilePaneSide,
        node_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser_for_side(pane) else {
            return;
        };
        if browser.node_id != node_id {
            return;
        }
        let state = FileNavigationState {
            bookmarks: browser.bookmarks.clone(),
            recent: browser.recent_directories.clone(),
        };
        let task_node = node_id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.save_file_navigation_blocking(&task_node, state) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    if let Some(browser) = this.file_browser_for_side_mut(pane)
                        && browser.node_id == node_id
                    {
                        browser.error =
                            Some(format!("无法保存目录收藏 ({}): {error}", error.code()));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn toggle_current_directory_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.path.is_empty() {
            return;
        }
        let path = browser.path.clone();
        let removed = browser
            .bookmarks
            .iter()
            .position(|bookmark| bookmark == &path)
            .map(|index| browser.bookmarks.remove(index))
            .is_some();
        if !removed {
            browser.bookmarks.insert(0, path.clone());
            browser.bookmarks.truncate(32);
        }
        let message = if removed {
            format!("已取消收藏 {path}")
        } else {
            format!("已收藏 {path}")
        };
        browser.status = Some(message.clone());
        self.model.activity = message;
        let node_id = browser.node_id.clone();
        cx.notify();
        self.persist_file_navigation(node_id, cx);
    }

    pub(super) fn open_bookmarked_directory(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        let node_id = browser.node_id.clone();
        self.load_files_directory(node_id, path, cx);
    }

    pub(super) fn enter_files_dir(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        let node_id = browser.node_id.clone();
        self.load_files_directory(node_id, path, cx);
    }

    pub(super) fn go_up_files(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        let Some(parent) = browser.parent.clone() else {
            return;
        };
        let node_id = browser.node_id.clone();
        self.load_files_directory(node_id, parent, cx);
    }

    pub(super) fn copy_file_entry(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        self.set_file_clipboard(entry, FileClipboardMode::Copy, cx);
    }

    pub(super) fn cut_file_entry(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        self.set_file_clipboard(entry, FileClipboardMode::Cut, cx);
    }

    fn set_file_clipboard(
        &mut self,
        entry: SftpEntry,
        mode: FileClipboardMode,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.protocol != MachineProtocol::Ssh {
            browser.status = Some("FTP/FTPS 不支持复制与移动剪贴板".to_owned());
            cx.notify();
            return;
        }
        if browser.loading
            || browser.file_action.is_some()
            || browser
                .clipboard
                .as_ref()
                .is_some_and(|clipboard| clipboard.busy)
        {
            return;
        }
        let action = match mode {
            FileClipboardMode::Copy => "已复制",
            FileClipboardMode::Cut => "已剪切",
        };
        let message = format!("{action} {}，进入目标目录后粘贴", entry.name);
        browser.clipboard = Some(FileClipboard {
            source: entry,
            mode,
            busy: false,
        });
        browser.error = None;
        browser.status = Some(message.clone());
        self.model.activity = message;
        cx.notify();
    }

    pub(super) fn clear_file_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser
            .clipboard
            .as_ref()
            .is_some_and(|clipboard| clipboard.busy)
        {
            return;
        }
        browser.clipboard = None;
        cx.notify();
    }

    pub(super) fn paste_file_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.protocol != MachineProtocol::Ssh {
            browser.error = Some("FTP/FTPS 不支持 SFTP 复制/剪切粘贴".to_owned());
            cx.notify();
            return;
        }
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        let Some(clipboard) = browser.clipboard.as_mut() else {
            return;
        };
        if clipboard.busy {
            return;
        }
        let directory = browser.path.clone();
        let source = clipboard.source.clone();
        let mode = clipboard.mode;
        let target_name = match mode {
            FileClipboardMode::Copy => unique_remote_name(&browser.entries, &[], &source.name),
            FileClipboardMode::Cut => source.name.clone(),
        };
        let target = join_remote_path(&directory, &target_name);
        if mode == FileClipboardMode::Cut && target == source.path {
            browser.status = Some("项目已在当前目录".to_owned());
            cx.notify();
            return;
        }
        if mode == FileClipboardMode::Cut
            && browser
                .entries
                .iter()
                .any(|entry| entry.name == target_name)
        {
            let message = format!("目标目录已存在同名项目 {target_name}，未执行剪切");
            browser.error = Some(message.clone());
            browser.status = None;
            self.model.activity = message;
            cx.notify();
            return;
        }
        clipboard.busy = true;
        browser.error = None;
        let verb = match mode {
            FileClipboardMode::Copy => "复制",
            FileClipboardMode::Cut => "移动",
        };
        browser.status = Some(format!("正在{verb} {} → {target}…", source.name));
        self.model.activity = format!("正在{verb} {} → {target}", source.name);
        cx.notify();

        let node_id = browser.node_id.clone();
        let task_node = node_id.clone();
        let task_source = source.path.clone();
        let task_target = target.clone();
        let task = cx.background_executor().spawn(async move {
            match mode {
                FileClipboardMode::Copy => {
                    runtime.copy_sftp_entry_blocking(&task_node, &task_source, &task_target)
                }
                FileClipboardMode::Cut => {
                    runtime.rename_sftp_entry_blocking(&task_node, &task_source, &task_target)
                }
            }
        });
        let source_name = source.name.clone();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_file_paste(node_id, directory, source_name, mode, result, cx);
            });
        })
        .detach();
    }

    fn finish_file_paste(
        &mut self,
        node_id: String,
        directory: String,
        source_name: String,
        mode: FileClipboardMode,
        result: Result<String, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let mut refresh = None;
        let outcome = {
            let Some(browser) = self.file_browser.as_mut() else {
                return;
            };
            if browser.node_id != node_id {
                return;
            }
            if let Some(clipboard) = browser.clipboard.as_mut() {
                clipboard.busy = false;
            }
            match result {
                Ok(target) => {
                    let action = match mode {
                        FileClipboardMode::Copy => "已复制",
                        FileClipboardMode::Cut => "已移动",
                    };
                    if mode == FileClipboardMode::Cut {
                        browser.clipboard = None;
                    }
                    let message = format!("{action} {source_name} → {target}");
                    browser.status = Some(message.clone());
                    browser.error = None;
                    if browser.path == directory {
                        refresh = Some((node_id, directory));
                    }
                    message
                }
                Err(error) if error.code() == "SFTP_CONFLICT" => {
                    let message = format!("粘贴冲突：{error}");
                    browser.error = Some(message.clone());
                    browser.status = None;
                    message
                }
                Err(error) => {
                    let message = format!("粘贴失败 ({}): {error}", error.code());
                    browser.error = Some(message.clone());
                    browser.status = None;
                    message
                }
            }
        };
        self.model.activity = outcome;
        if let Some((node_id, directory)) = refresh {
            self.load_files_directory(node_id, directory, cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn download_and_open_file(&mut self, remote_path: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        let node_id = browser.node_id.clone();
        let node_name = browser.node_name.clone();
        let protocol = browser.protocol;
        let name = remote_path
            .rsplit('/')
            .next()
            .unwrap_or(&remote_path)
            .to_owned();
        browser.busy = Some(name.clone());
        browser.error = None;
        browser.status = Some(format!("正在下载 {name}…"));
        self.model.activity = format!("正在下载 {name}…");
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            match protocol {
                MachineProtocol::Ftp | MachineProtocol::Ftps => runtime
                    .download_ftp_file_blocking(&node_id, &remote_path)
                    .map(|downloaded| (downloaded.local_path, downloaded.bytes)),
                MachineProtocol::Ssh => runtime
                    .download_sftp_file_blocking(&node_id, &remote_path)
                    .map(|downloaded| (downloaded.local_path, downloaded.bytes)),
                MachineProtocol::Telnet => Err(RuntimeError::InvalidArgument(
                    "Telnet 不支持文件下载".to_owned(),
                )),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(browser) = this.file_browser.as_mut() else {
                    return;
                };
                browser.busy = None;
                match result {
                    Ok((local_path, bytes)) => match open_with_default_app(&local_path) {
                        Ok(()) => {
                            let message =
                                format!("已下载 {name} · {}，并用本机应用打开", format_size(bytes));
                            browser.status = Some(message.clone());
                            this.model.activity = message;
                        }
                        Err(error) => {
                            let message = format!(
                                "已下载 {name} · {}，但打开本机应用失败: {error}",
                                format_size(bytes)
                            );
                            browser.error = Some(message.clone());
                            this.model.activity = message;
                        }
                    },
                    Err(error) => {
                        let message = format!("下载失败 ({}): {error}", error.code());
                        browser.error = Some(message.clone());
                        browser.status = None;
                        this.model.activity = format!("{node_name} 文件下载失败: {message}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn cleanup_local_download_cache(&mut self, cx: &mut Context<Self>) {
        let result = self
            .open_runtime()
            .ok_or_else(|| RuntimeError::InvalidArgument("当前工作区未解锁".to_owned()))
            .and_then(|runtime| runtime.cleanup_sftp_downloads_blocking(None));
        let (message, failed) = match result {
            Ok(report) => {
                let mut message = format!(
                    "已清理下载缓存：移除 {} 个文件 / {} 个空目录，释放 {}，保留 {} 个文件（{}）",
                    report.removed_files,
                    report.removed_directories,
                    format_size(report.freed_bytes),
                    report.kept_files,
                    format_size(report.kept_bytes)
                );
                if report.removed_stale_partials > 0 {
                    message.push_str(&format!(
                        " · 含 {} 个陈旧临时文件",
                        report.removed_stale_partials
                    ));
                }
                if report.skipped_symlinks > 0 {
                    message.push_str(&format!(" · 跳过 {} 个符号链接", report.skipped_symlinks));
                }
                if report.failed > 0 {
                    message.push_str(&format!(" · {} 项无法删除", report.failed));
                }
                (message, report.failed > 0)
            }
            Err(error) => (
                format!("清理下载缓存失败 ({}): {error}", error.code()),
                true,
            ),
        };
        self.model.activity = message.clone();
        if let Some(browser) = self.file_browser.as_mut() {
            if failed {
                browser.error = Some(message);
                browser.status = None;
            } else {
                browser.error = None;
                browser.status = Some(message);
            }
        }
        cx.notify();
    }

    pub(super) fn pick_download_directory(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        if !entry.is_dir {
            return;
        }
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.protocol != MachineProtocol::Ssh {
            self.model.activity = "FTP/FTPS 暂不支持递归下载整个目录".to_owned();
            cx.notify();
            return;
        }
        if browser.loading || browser.busy.is_some() || !self.is_runtime_open() {
            return;
        }
        let node_id = browser.node_id.clone();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择递归下载目录的本地保存位置".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(parent) = paths.pop() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.start_download_directory(node_id, entry, parent, cx);
            });
        })
        .detach();
    }

    fn start_download_directory(
        &mut self,
        node_id: String,
        entry: SftpEntry,
        local_parent: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.node_id != node_id || browser.loading || browser.busy.is_some() {
            return;
        }
        if browser.protocol != MachineProtocol::Ssh {
            browser.busy = None;
            browser.error = Some("FTP/FTPS 暂不支持递归下载整个目录".to_owned());
            cx.notify();
            return;
        }
        let name = entry.name.clone();
        browser.busy = Some(name.clone());
        browser.error = None;
        browser.status = Some(format!("正在递归下载目录 {name}…"));
        self.model.activity = format!("正在递归下载 {name} → {}", local_parent.display());
        cx.notify();
        let task_node = node_id.clone();
        let task_path = entry.path;
        let task = cx.background_executor().spawn(async move {
            runtime.download_sftp_directory_blocking(&task_node, &task_path, &local_parent)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_download_directory(node_id, name, result, cx);
            });
        })
        .detach();
    }

    fn finish_download_directory(
        &mut self,
        node_id: String,
        name: String,
        result: Result<orbit_runtime::DownloadedDirectory, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.node_id != node_id {
            return;
        }
        if browser.busy.as_deref() == Some(name.as_str()) {
            browser.busy = None;
        }
        match result {
            Ok(downloaded) => {
                let message = format!(
                    "已下载目录 {name} · {} 文件 / {} 子目录 · {} → {}",
                    downloaded.files,
                    downloaded.directories,
                    format_size(downloaded.bytes),
                    downloaded.local_path.display()
                );
                browser.error = None;
                browser.status = Some(message.clone());
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("目录下载失败 ({}): {error}", error.code());
                browser.error = Some(message.clone());
                browser.status = None;
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    pub(super) fn handle_file_entry(
        &mut self,
        entry: SftpEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if entry.is_dir {
            self.enter_files_dir(entry.path, cx);
        } else if self
            .file_browser
            .as_ref()
            .is_some_and(|browser| browser.protocol != MachineProtocol::Ssh)
        {
            self.download_and_open_file(entry.path, cx);
        } else if is_editable_text_file(&entry.name) {
            self.open_file_editor(entry, window, cx);
        } else {
            self.open_hex_viewer(entry, cx);
        }
    }

    pub(super) fn open_hex_viewer(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.protocol != MachineProtocol::Ssh {
            self.download_and_open_file(entry.path, cx);
            return;
        }
        if self.hex_viewer.as_ref().is_some_and(|viewer| {
            viewer.node_id == browser.node_id
                && viewer.path == entry.path
                && !viewer.loading
                && viewer.error.is_none()
        }) {
            return;
        }
        let node_id = browser.node_id.clone();
        let path = entry.path.clone();
        self.hex_viewer = Some(HexViewer {
            node_id: node_id.clone(),
            path: path.clone(),
            name: entry.name.clone(),
            loading: true,
            error: None,
            preview: None,
        });
        self.model.activity = format!("正在读取 {} 的十六进制预览…", entry.name);
        cx.notify();
        let task_node = node_id.clone();
        let task_path = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.read_sftp_hex_preview_blocking(&task_node, &task_path) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_hex_viewer_load(node_id, path, result, cx);
            });
        })
        .detach();
    }

    fn finish_hex_viewer_load(
        &mut self,
        node_id: String,
        path: String,
        result: Result<HexPreview, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = self.hex_viewer.as_mut() else {
            return;
        };
        if viewer.node_id != node_id || viewer.path != path {
            return;
        }
        viewer.loading = false;
        match result {
            Ok(preview) => {
                let message = format!(
                    "已读取 {} · {} · 显示 {} 字节",
                    viewer.name,
                    format_size(preview.total_size),
                    preview.bytes.len()
                );
                viewer.preview = Some(preview);
                viewer.error = None;
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("十六进制预览失败 ({}): {error}", error.code());
                viewer.preview = None;
                viewer.error = Some(message.clone());
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    pub(super) fn retry_hex_viewer(&mut self, cx: &mut Context<Self>) {
        let Some(viewer) = self.hex_viewer.as_ref() else {
            return;
        };
        let entry = SftpEntry {
            name: viewer.name.clone(),
            path: viewer.path.clone(),
            is_dir: false,
            is_symlink: false,
            size: 0,
            modified_ms: None,
            permissions: None,
        };
        self.open_hex_viewer(entry, cx);
    }

    pub(super) fn close_hex_viewer(&mut self, cx: &mut Context<Self>) {
        self.hex_viewer = None;
        cx.notify();
    }

    pub(super) fn download_hex_viewer_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.hex_viewer.as_ref().map(|viewer| viewer.path.clone()) else {
            return;
        };
        self.download_and_open_file(path, cx);
    }

    pub(super) fn open_file_editor(
        &mut self,
        entry: SftpEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some((node_id, path, name)) = self.file_browser.as_ref().map(|browser| {
            (
                browser.node_id.clone(),
                entry.path.clone(),
                entry.name.clone(),
            )
        }) else {
            return;
        };
        if self
            .file_browser
            .as_ref()
            .is_some_and(|browser| browser.protocol != MachineProtocol::Ssh)
        {
            self.download_and_open_file(path, cx);
            return;
        }
        if let Some(editor) = self.file_editor.as_ref() {
            let same_file = editor.node_id == node_id
                && editor.path == path
                && !editor.loading
                && editor.error.is_none();
            if same_file {
                return;
            }
            let dirty =
                editor.revision.is_some() && editor.input.read(cx).value() != editor.original;
            if dirty {
                if let Some(editor) = self.file_editor.as_mut() {
                    editor.confirm_close = true;
                }
                self.model.activity = "当前文件有未保存修改，请先保存或关闭编辑器。".to_owned();
                cx.notify();
                return;
            }
        }
        let language = language_for_path(&path);
        let input = cx.new(|cx| {
            EditorState::new(window, cx)
                .searchable(true)
                .language(language)
                .soft_wrap(true)
                .folding(true)
        });
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(editor) = this.file_editor.as_mut() {
                    editor.confirm_close = false;
                }
                this.refresh_editor_diff_cache(cx);
                cx.notify();
            }
        });
        let render_subscription = cx.observe(&input, |_, _, cx| cx.notify());
        self.file_editor = Some(FileEditor {
            node_id: node_id.clone(),
            path: path.clone(),
            name: name.clone(),
            input,
            original: String::new(),
            revision: None,
            encoding: TextEncoding::Utf8,
            line_ending: LineEnding::Lf,
            save_as: None,
            loading: true,
            saving: false,
            error: None,
            conflict: false,
            status: Some(format!("正在打开 {name}…")),
            confirm_close: false,
            merge: None,
            diff_visible: false,
            diff_cache: RefCell::new(None),
            goto_line: None,
            _subscription: subscription,
            _render_subscription: render_subscription,
        });
        self.model.activity = format!("正在打开 {path}…");
        cx.notify();
        self.spawn_editor_load(runtime, node_id, path, window, cx);
    }

    pub(super) fn spawn_editor_load(
        &mut self,
        runtime: NativeRuntime,
        node_id: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task_node_id = node_id.clone();
        let task_path = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.read_sftp_text_file_blocking(&task_node_id, &task_path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|window, app| {
                let _ = this.update(app, |shell, cx| {
                    shell.finish_editor_load(node_id, path, result, window, cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn finish_editor_load(
        &mut self,
        node_id: String,
        path: String,
        result: Result<TextFile, RuntimeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = {
            let Some(editor) = self.file_editor.as_mut() else {
                return;
            };
            if editor.node_id != node_id || editor.path != path {
                return;
            }
            editor.loading = false;
            match result {
                Ok(file) => {
                    editor.original = file.content.clone();
                    editor.revision = Some(file.revision.clone());
                    editor.encoding = file.encoding;
                    editor.line_ending = file.line_ending;
                    editor.error = None;
                    editor.conflict = false;
                    editor.merge = None;
                    editor.goto_line = None;
                    editor.status = Some(format!(
                        "已加载 · {} · {} · {}",
                        format_size(file.revision.size),
                        file.encoding.label(),
                        file.line_ending.label()
                    ));
                    let indentation = detect_indentation(&file.content);
                    let input = editor.input.clone();
                    input.update(cx, |state, cx| {
                        state.set_readonly(false, cx);
                        state.set_value(file.content, window, cx);
                        state.set_tab_size(indentation, cx);
                    });
                    input.update(cx, |state, cx| state.focus(window, cx));
                    format!(
                        "已打开 {path} · {} · {} · {}",
                        format_size(file.revision.size),
                        file.encoding.label(),
                        file.line_ending.label()
                    )
                }
                Err(error) => {
                    let message = format!("无法打开文本文件 ({}): {error}", error.code());
                    editor.error = Some(message.clone());
                    editor.status = None;
                    message
                }
            }
        };
        self.model.activity = outcome;
        self.refresh_editor_diff_cache(cx);
        cx.notify();
    }

    pub(super) fn reload_file_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        if editor.loading || editor.saving {
            return;
        }
        if editor
            .merge
            .as_ref()
            .is_some_and(|merge| merge.loading_remote)
        {
            return;
        }
        let current = editor.input.read(cx).value().to_string();
        let preserve_local = editor.revision.is_some()
            && (current != editor.original || editor.conflict || editor.merge.is_some());
        if preserve_local {
            self.begin_editor_conflict_fetch(runtime, window, cx);
            return;
        }
        let node_id = editor.node_id.clone();
        let path = editor.path.clone();
        if let Some(editor) = self.file_editor.as_mut() {
            editor.loading = true;
            editor.error = None;
            editor.conflict = false;
            editor.merge = None;
            editor.confirm_close = false;
            editor.status = Some("正在重新加载…".to_owned());
        }
        self.model.activity = format!("正在重新加载 {path}…");
        cx.notify();
        self.spawn_editor_load(runtime, node_id, path, window, cx);
    }

    pub(super) fn refresh_editor_diff_cache(&self, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        if !editor.diff_visible {
            editor.diff_cache.replace(None);
            return;
        }
        let current = editor.input.read(cx).value().to_string();
        let up_to_date = {
            let cache = editor.diff_cache.borrow();
            cache
                .as_ref()
                .is_some_and(|cache| cache.original == editor.original && cache.current == current)
        };
        if !up_to_date {
            let result = diff_lines(&editor.original, &current);
            editor.diff_cache.replace(Some(EditorDiffCache {
                original: editor.original.clone(),
                current,
                result,
            }));
        }
    }

    pub(super) fn toggle_editor_diff(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_mut() else {
            return;
        };
        if editor.loading {
            return;
        }
        editor.diff_visible = !editor.diff_visible;
        editor.diff_cache.replace(None);
        let opening = editor.diff_visible;
        if opening {
            self.refresh_editor_diff_cache(cx);
        }
        cx.notify();
    }

    pub(super) fn open_editor_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        if editor.loading || editor.revision.is_none() {
            return;
        }
        if let Some(goto_line) = editor.goto_line.as_ref() {
            let input = goto_line.input.clone();
            input.update(cx, |state, cx| state.focus(window, cx));
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("行号，例如 42"));
        input.update(cx, |state, cx| state.focus(window, cx));
        if let Some(editor) = self.file_editor.as_mut() {
            editor.goto_line = Some(GoToLineState { input, error: None });
            editor.confirm_close = false;
        }
        cx.notify();
    }

    pub(super) fn cancel_editor_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_mut() else {
            return;
        };
        editor.goto_line = None;
        let input = editor.input.clone();
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn confirm_editor_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        let Some(goto_line) = editor.goto_line.as_ref() else {
            return;
        };
        let input = editor.input.clone();
        let raw = goto_line.input.read(cx).value().trim().to_owned();
        let total_lines = line_count(&input.read(cx).value());
        let line = raw
            .parse::<usize>()
            .ok()
            .filter(|line| (1..=total_lines).contains(line));
        let Some(line) = line else {
            if let Some(goto_line) = self
                .file_editor
                .as_mut()
                .and_then(|editor| editor.goto_line.as_mut())
            {
                goto_line.error = Some(format!("请输入 1 到 {total_lines} 之间的行号"));
            }
            cx.notify();
            return;
        };
        let row = u32::try_from(line - 1).unwrap_or(u32::MAX);
        input.update(cx, |state, cx| {
            state.set_cursor_position(gpui_kit::base::input::Position::new(row, 0), window, cx);
        });
        if let Some(editor) = self.file_editor.as_mut() {
            editor.goto_line = None;
            editor.status = Some(format!("已跳转到第 {line} 行"));
        }
        cx.notify();
    }

    pub(super) fn prepare_editor_conflict_merge(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(String, String)> {
        let (node_id, path, input) = {
            let editor = self.file_editor.as_mut()?;
            let current = editor.input.read(cx).value().to_string();
            let node_id = editor.node_id.clone();
            let path = editor.path.clone();
            let input = editor.input.clone();
            let base = editor.original.clone();
            editor.merge = Some(EditorMergeState::pending(base, current));
            editor.conflict = true;
            editor.error = None;
            editor.confirm_close = false;
            editor.goto_line = None;
            editor.status = Some("检测到远端变化，正在读取远端内容以生成合并预览…".to_owned());
            (node_id, path, input)
        };
        input.update(cx, |state, cx| state.set_readonly(true, cx));
        Some((node_id, path))
    }

    pub(super) fn begin_editor_conflict_fetch(
        &mut self,
        runtime: NativeRuntime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((node_id, path)) = self.prepare_editor_conflict_merge(cx) else {
            return;
        };
        self.model.activity = format!("检测到远端文件变化，正在读取 {path} 以准备合并…");
        self.spawn_editor_conflict_load(runtime, node_id, path, window, cx);
        cx.notify();
    }

    fn spawn_editor_conflict_load(
        &mut self,
        runtime: NativeRuntime,
        node_id: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task_node_id = node_id.clone();
        let task_path = path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.read_sftp_text_file_blocking(&task_node_id, &task_path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|window, app| {
                let _ = this.update(app, |shell, cx| {
                    shell.finish_editor_conflict_load(node_id, path, result, window, cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn finish_editor_conflict_load(
        &mut self,
        node_id: String,
        path: String,
        result: Result<TextFile, RuntimeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (outcome, editable_input) = {
            let Some(editor) = self.file_editor.as_mut() else {
                return;
            };
            if editor.node_id != node_id || editor.path != path {
                return;
            }
            let Some(merge) = editor.merge.as_mut() else {
                return;
            };
            if !merge.loading_remote {
                return;
            }
            match result {
                Ok(file) => {
                    merge.install_remote(EditorMergeRemote {
                        content: file.content,
                        revision: file.revision,
                        encoding: file.encoding,
                        line_ending: file.line_ending,
                    });
                    let conflicts = merge.merged.as_ref().map_or(0, |merged| merged.conflicts);
                    let too_large = merge
                        .merged
                        .as_ref()
                        .is_some_and(|merged| !merged.has_usable_result());
                    let approximate = merge
                        .merged
                        .as_ref()
                        .is_some_and(|merged| merged.approximate);
                    let message = if too_large {
                        "远端已变化，但文件超过自动合并上限；本地与远端内容均已保留，请选择本地覆盖、采用远端或另存为。"
                            .to_owned()
                    } else if conflicts > 0 {
                        format!(
                            "远端已变化：自动合并发现 {conflicts} 处冲突，本地与远端内容均已保留，请选择处理策略。"
                        )
                    } else if approximate {
                        "远端已变化：已使用分块降级结果完成自动合并，请仔细检查后应用。".to_owned()
                    } else {
                        "远端已变化：已自动合并双方修改，请检查合并结果后应用。".to_owned()
                    };
                    editor.error = None;
                    editor.conflict = true;
                    editor.status = Some(message.clone());
                    (format!("{path}：{message}"), None)
                }
                Err(error) => {
                    let message = format_editor_conflict_error(&error);
                    merge.error = Some(message.clone());
                    merge.remote = None;
                    merge.remote_diff = None;
                    merge.merged = None;
                    merge.loading_remote = false;
                    editor.error = Some(message.clone());
                    editor.status = None;
                    editor.conflict = true;
                    (message, Some(editor.input.clone()))
                }
            }
        };
        if let Some(input) = editable_input {
            input.update(cx, |state, cx| {
                state.set_readonly(false, cx);
                state.focus(window, cx);
            });
        }
        self.model.activity = outcome;
        self.refresh_editor_diff_cache(cx);
        cx.notify();
    }

    pub(super) fn retry_editor_merge_load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        self.begin_editor_conflict_fetch(runtime, window, cx);
    }

    pub(super) fn resolve_editor_merge_local(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        let Some(merge) = editor.merge.as_ref() else {
            return;
        };
        if merge.loading_remote {
            return;
        }
        let Some(remote) = merge.remote.clone() else {
            return;
        };
        let local = editor.input.read(cx).value().to_string();
        let message = if local == remote.content {
            "本地内容与远端一致，已解除冲突。".to_owned()
        } else {
            "已选择本地覆盖；点击保存写入远端（保存仍会校验远端版本）。".to_owned()
        };
        let input = editor.input.clone();
        if let Some(editor) = self.file_editor.as_mut() {
            editor.original = remote.content;
            editor.revision = Some(remote.revision);
            editor.encoding = remote.encoding;
            editor.line_ending = remote.line_ending;
            editor.merge = None;
            editor.conflict = false;
            editor.error = None;
            editor.goto_line = None;
            editor.status = Some(message.clone());
        }
        input.update(cx, |state, cx| {
            state.set_readonly(false, cx);
            state.focus(window, cx);
        });
        self.model.activity = message;
        self.refresh_editor_diff_cache(cx);
        cx.notify();
    }

    pub(super) fn resolve_editor_merge_remote(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        let Some(merge) = editor.merge.as_ref() else {
            return;
        };
        if merge.loading_remote {
            return;
        }
        let Some(remote) = merge.remote.clone() else {
            return;
        };
        let input = editor.input.clone();
        let content = remote.content.clone();
        input.update(cx, |state, cx| {
            state.set_readonly(false, cx);
            state.set_value(content.clone(), window, cx);
            state.set_tab_size(detect_indentation(&content), cx);
            state.focus(window, cx);
        });
        let message = "已采用远端内容，本地未保存修改已放弃。".to_owned();
        if let Some(editor) = self.file_editor.as_mut() {
            editor.original = remote.content;
            editor.revision = Some(remote.revision);
            editor.encoding = remote.encoding;
            editor.line_ending = remote.line_ending;
            editor.merge = None;
            editor.conflict = false;
            editor.error = None;
            editor.goto_line = None;
            editor.status = Some(message.clone());
        }
        self.model.activity = message;
        self.refresh_editor_diff_cache(cx);
        cx.notify();
    }

    pub(super) fn apply_editor_merge_result(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        if editor.merge.is_none() {
            return;
        }
        let current = editor.input.read(cx).value().to_string();
        if let Some(merge) = self
            .file_editor
            .as_mut()
            .and_then(|editor| editor.merge.as_mut())
            && !merge.loading_remote
            && merge.remote.is_some()
            && merge.local != current
        {
            merge.refresh_local(current);
        }
        let (merged, remote, conflicts, approximate, input) = {
            let Some(editor) = self.file_editor.as_ref() else {
                return;
            };
            let Some(merge) = editor.merge.as_ref() else {
                return;
            };
            if merge.loading_remote {
                return;
            }
            let Some(remote) = merge.remote.clone() else {
                return;
            };
            let Some(merged) = merge.merged.as_ref() else {
                return;
            };
            if !merged.has_usable_result() {
                return;
            }
            (
                merged.content.clone(),
                remote,
                merged.conflicts,
                merged.approximate,
                editor.input.clone(),
            )
        };
        input.update(cx, |state, cx| {
            state.set_readonly(false, cx);
            state.set_value(merged.clone(), window, cx);
            state.set_tab_size(detect_indentation(&merged), cx);
            state.focus(window, cx);
        });
        let message = match (conflicts, approximate) {
            (0, true) => "已应用分块降级合并结果；请检查后保存。".to_owned(),
            (0, false) => "已应用自动合并结果；请检查后保存。".to_owned(),
            (count, true) => {
                format!("已应用分块降级合并结果（含 {count} 处冲突标记）；请编辑后保存。")
            }
            (count, false) => {
                format!("已应用合并结果（含 {count} 处冲突标记）；请编辑后保存。")
            }
        };
        if let Some(editor) = self.file_editor.as_mut() {
            editor.original = remote.content;
            editor.revision = Some(remote.revision);
            editor.encoding = remote.encoding;
            editor.line_ending = remote.line_ending;
            editor.merge = None;
            editor.conflict = false;
            editor.error = None;
            editor.goto_line = None;
            editor.status = Some(message.clone());
        }
        self.model.activity = message;
        self.refresh_editor_diff_cache(cx);
        cx.notify();
    }

    pub(super) fn save_file_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        if editor.loading || editor.saving || editor.merge.is_some() {
            return;
        }
        let Some(revision) = editor.revision.clone() else {
            return;
        };
        let content = editor.input.read(cx).value().to_string();
        let node_id = editor.node_id.clone();
        let path = editor.path.clone();
        let name = editor.name.clone();
        let encoding = editor.encoding;
        let line_ending = editor.line_ending;
        if content == editor.original {
            if let Some(editor) = self.file_editor.as_mut() {
                editor.status = Some("没有需要保存的修改".to_owned());
            }
            cx.notify();
            return;
        }
        if let Some(editor) = self.file_editor.as_mut() {
            editor.saving = true;
            editor.error = None;
            editor.conflict = false;
            editor.confirm_close = false;
            editor.status = Some(format!("正在保存 {name}…"));
        }
        self.model.activity = format!("正在保存 {path}…");
        cx.notify();
        let task_node_id = node_id.clone();
        let task_path = path.clone();
        let task_content = content.clone();
        let task = cx.background_executor().spawn(async move {
            runtime.save_sftp_text_file_blocking(
                &task_node_id,
                &task_path,
                &task_content,
                Some(&revision),
                encoding,
                line_ending,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|window, app| {
                let _ = this.update(app, |shell, cx| {
                    shell.finish_editor_save(node_id, path, result, window, cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn finish_editor_save(
        &mut self,
        node_id: String,
        path: String,
        result: Result<TextFile, RuntimeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut saved = false;
        let mut conflict_detected = false;
        let outcome = {
            let Some(editor) = self.file_editor.as_mut() else {
                return;
            };
            if editor.node_id != node_id || editor.path != path {
                return;
            }
            editor.saving = false;
            match result {
                Ok(saved_file) => {
                    editor.original = saved_file.content;
                    editor.revision = Some(saved_file.revision.clone());
                    editor.encoding = saved_file.encoding;
                    editor.line_ending = saved_file.line_ending;
                    editor.error = None;
                    editor.conflict = false;
                    editor.merge = None;
                    editor.goto_line = None;
                    editor.status = Some(format!(
                        "已保存 · {} · {} · {}",
                        format_size(saved_file.revision.size),
                        saved_file.encoding.label(),
                        saved_file.line_ending.label()
                    ));
                    saved = true;
                    format!(
                        "已保存 {path} · {} · {} · {}",
                        format_size(saved_file.revision.size),
                        saved_file.encoding.label(),
                        saved_file.line_ending.label()
                    )
                }
                Err(error) if error.code() == "SFTP_CONFLICT" => {
                    editor.conflict = true;
                    editor.error = None;
                    editor.status =
                        Some("检测到远端变化，正在读取远端内容以生成合并预览…".to_owned());
                    conflict_detected = true;
                    "检测到远端变化，未写入远端；正在准备本地与远端的三方合并。".to_owned()
                }
                Err(error) => {
                    let message = format!("保存失败 ({}): {error}", error.code());
                    editor.error = Some(message.clone());
                    editor.status = None;
                    message
                }
            }
        };
        self.model.activity = outcome;
        if conflict_detected {
            if let Some(runtime) = self.open_runtime() {
                self.begin_editor_conflict_fetch(runtime, window, cx);
            }
            return;
        }
        if let Some(editor) = self.file_editor.as_ref() {
            let input = editor.input.clone();
            input.update(cx, |state, cx| {
                if saved {
                    state.set_readonly(false, cx);
                }
                state.focus(window, cx);
            });
        }
        self.refresh_editor_diff_cache(cx);
        cx.notify();
    }

    pub(super) fn open_editor_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        if editor.loading || editor.saving || editor.save_as.is_some() || editor.revision.is_none()
        {
            return;
        }
        let path = editor.path.clone();
        let input = cx
            .new(|cx| InputState::new(window, cx).placeholder("远端保存路径，例如 /etc/app.conf"));
        input.update(cx, |state, cx| state.set_value(path, window, cx));
        input.update(cx, |state, cx| state.focus(window, cx));
        if let Some(editor) = self.file_editor.as_mut() {
            editor.save_as = Some(SaveAsState {
                input,
                error: None,
                saving: false,
            });
            editor.confirm_close = false;
        }
        cx.notify();
    }

    pub(super) fn cancel_editor_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_mut() else {
            return;
        };
        editor.save_as = None;
        let input = editor.input.clone();
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn confirm_editor_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        let Some(save_as) = editor.save_as.as_ref() else {
            return;
        };
        if save_as.saving || editor.loading || editor.saving {
            return;
        }
        let target = save_as.input.read(cx).value().trim().to_owned();
        if target.is_empty() || target.ends_with('/') {
            if let Some(save_as) = self
                .file_editor
                .as_mut()
                .and_then(|editor| editor.save_as.as_mut())
            {
                save_as.error = Some("请输入完整的远端文件路径".to_owned());
            }
            cx.notify();
            return;
        }
        if target == editor.path {
            if let Some(save_as) = self
                .file_editor
                .as_mut()
                .and_then(|editor| editor.save_as.as_mut())
            {
                save_as.error = Some("目标路径与当前文件相同，请直接保存或输入新路径".to_owned());
            }
            cx.notify();
            return;
        }
        let content = editor.input.read(cx).value().to_string();
        let encoding = editor.encoding;
        let line_ending = editor.line_ending;
        let node_id = editor.node_id.clone();
        if let Some(save_as) = self
            .file_editor
            .as_mut()
            .and_then(|editor| editor.save_as.as_mut())
        {
            save_as.saving = true;
            save_as.error = None;
        }
        self.model.activity = format!("正在另存为 {target}…");
        cx.notify();
        let task_node_id = node_id.clone();
        let task_target = target.clone();
        let task_content = content.clone();
        let task = cx.background_executor().spawn(async move {
            runtime.save_sftp_text_file_blocking(
                &task_node_id,
                &task_target,
                &task_content,
                None,
                encoding,
                line_ending,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|window, app| {
                let _ = this.update(app, |shell, cx| {
                    shell.finish_editor_save_as(node_id, result, window, cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn finish_editor_save_as(
        &mut self,
        node_id: String,
        result: Result<TextFile, RuntimeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut saved_message = None;
        {
            let Some(editor) = self.file_editor.as_mut() else {
                return;
            };
            if editor.node_id != node_id {
                return;
            }
            let Some(save_as) = editor.save_as.as_mut() else {
                return;
            };
            save_as.saving = false;
            match result {
                Ok(saved) => {
                    let name = saved
                        .path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&saved.path)
                        .to_owned();
                    let message = format!(
                        "已另存为 {} · {} · {} · {}",
                        saved.path,
                        format_size(saved.revision.size),
                        saved.encoding.label(),
                        saved.line_ending.label()
                    );
                    editor.path = saved.path;
                    editor.name = name;
                    editor.original = saved.content;
                    editor.revision = Some(saved.revision);
                    editor.encoding = saved.encoding;
                    editor.line_ending = saved.line_ending;
                    editor.error = None;
                    editor.conflict = false;
                    editor.merge = None;
                    editor.goto_line = None;
                    editor.status = Some(message.clone());
                    editor.save_as = None;
                    saved_message = Some(message);
                }
                Err(error) if error.code() == "SFTP_CONFLICT" => {
                    save_as.error = Some("目标路径已存在文件，另存为不会覆盖现有文件。".to_owned());
                }
                Err(error) => {
                    save_as.error = Some(format!("另存为失败 ({}): {error}", error.code()));
                }
            }
        }
        if let Some(message) = saved_message {
            self.model.activity = message;
            if self.file_browser.is_some() {
                self.refresh_files(cx);
            }
            if let Some(editor) = self.file_editor.as_ref() {
                let input = editor.input.clone();
                input.update(cx, |state, cx| {
                    state.set_readonly(false, cx);
                    state.focus(window, cx);
                });
            }
            self.refresh_editor_diff_cache(cx);
        }
        cx.notify();
    }

    pub(super) fn request_close_file_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_ref() else {
            return;
        };
        let dirty = editor.input.read(cx).value() != editor.original;
        if dirty {
            if let Some(editor) = self.file_editor.as_mut() {
                editor.confirm_close = true;
            }
            cx.notify();
            return;
        }
        self.discard_file_editor(cx);
    }

    pub(super) fn cancel_close_file_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.file_editor.as_mut() {
            editor.confirm_close = false;
        }
        cx.notify();
    }

    pub(super) fn discard_file_editor(&mut self, cx: &mut Context<Self>) {
        self.file_editor = None;
        if self.file_browser.is_some() {
            self.refresh_files(cx);
        }
        cx.notify();
    }

    pub(super) fn pick_upload_file(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || !self.is_runtime_open() {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择要上传的文件（可多选）".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| this.enqueue_uploads(paths, cx));
        })
        .detach();
    }

    pub(super) fn pick_upload_folder(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.protocol != MachineProtocol::Ssh {
            self.model.activity = "FTP/FTPS 暂不支持递归上传文件夹，请多选文件上传".to_owned();
            cx.notify();
            return;
        }
        if browser.loading || !self.is_runtime_open() {
            return;
        }
        let node_id = browser.node_id.clone();
        let directory = browser.path.clone();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择要递归上传的文件夹".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(root) = paths.pop() else {
                return;
            };
            let scan_root = root.clone();
            let task = cx
                .background_executor()
                .spawn(async move { scan_upload_folder(&scan_root) });
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_upload_folder_scan(node_id, directory, root, result, cx);
            });
        })
        .detach();
    }

    fn finish_upload_folder_scan(
        &mut self,
        node_id: String,
        directory: String,
        root: PathBuf,
        result: Result<Vec<LocalUploadFile>, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        if !self
            .file_browser
            .as_ref()
            .is_some_and(|browser| browser.node_id == node_id && browser.path == directory)
        {
            self.model.activity = "目录或节点已切换，本次文件夹上传已取消".to_owned();
            cx.notify();
            return;
        }
        match result {
            Ok(files) if files.is_empty() => {
                if let Some(browser) = self.file_browser.as_mut() {
                    browser.error = Some("所选文件夹没有可上传的文件".to_owned());
                    browser.status = None;
                }
                self.model.activity = "所选文件夹没有可上传的文件".to_owned();
                cx.notify();
            }
            Ok(files) => self.enqueue_upload_folder(root, files, cx),
            Err(error) => {
                let message = format!("无法读取上传文件夹 ({}): {error}", error.code());
                if let Some(browser) = self.file_browser.as_mut() {
                    browser.error = Some(message.clone());
                    browser.status = None;
                }
                self.model.activity = message;
                cx.notify();
            }
        }
    }

    pub(super) fn enqueue_upload_folder(
        &mut self,
        root: PathBuf,
        files: Vec<LocalUploadFile>,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        let Some(root_name) = root
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
        else {
            browser.error = Some("上传文件夹名称无效".to_owned());
            browser.status = None;
            cx.notify();
            return;
        };
        let base = browser.path.clone();
        let base_prefix = if base == "/" {
            "/".to_owned()
        } else {
            format!("{}/", base.trim_end_matches('/'))
        };
        let reserved = browser
            .uploads
            .iter()
            .filter(|task| !matches!(task.status, UploadTaskStatus::Cancelled))
            .filter_map(|task| task.remote_path.strip_prefix(&base_prefix))
            .map(|path| path.split('/').next().unwrap_or_default().to_owned())
            .collect::<Vec<_>>();
        let remote_root_name = unique_remote_name(&browser.entries, &reserved, &root_name);
        let relative_prefix = format!("{root_name}/");
        let mut added = 0_usize;
        for file in files {
            let relative = file
                .relative_path
                .strip_prefix(&relative_prefix)
                .unwrap_or(&file.relative_path);
            let remote_path = join_remote_path(&base, &format!("{remote_root_name}/{relative}"));
            let id = browser.next_upload_id;
            browser.next_upload_id += 1;
            browser.uploads.push(UploadTask {
                id,
                local_path: file.local_path,
                local_name: file.relative_path,
                remote_path,
                progress: Arc::new(Mutex::new(UploadProgress {
                    sent: 0,
                    total: Some(file.size),
                })),
                cancel: CancellationToken::new(),
                status: UploadTaskStatus::Queued,
            });
            added += 1;
        }
        if added == 0 {
            return;
        }
        browser.error = None;
        browser.status = Some(format!(
            "已加入上传队列 · 文件夹 {remote_root_name} · {added} 个文件"
        ));
        self.model.activity = browser.status.clone().unwrap_or_default();
        cx.notify();
        self.start_next_upload(cx);
    }

    pub(super) fn enqueue_uploads(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        let mut added = 0_usize;
        for local_path in paths {
            let Some(local_name) = local_path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
            else {
                continue;
            };
            let total = std::fs::metadata(&local_path)
                .ok()
                .map(|metadata| metadata.len());
            let reserved: Vec<String> = browser
                .uploads
                .iter()
                .filter(|task| !matches!(task.status, UploadTaskStatus::Cancelled))
                .map(|task| {
                    task.remote_path
                        .rsplit('/')
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                })
                .collect();
            let remote_name = unique_remote_name(&browser.entries, &reserved, &local_name);
            let remote_path = join_remote_path(&browser.path, &remote_name);
            let id = browser.next_upload_id;
            browser.next_upload_id += 1;
            browser.uploads.push(UploadTask {
                id,
                local_path,
                local_name,
                remote_path,
                progress: Arc::new(Mutex::new(UploadProgress { sent: 0, total })),
                cancel: CancellationToken::new(),
                status: UploadTaskStatus::Queued,
            });
            added += 1;
        }
        if added == 0 {
            return;
        }
        if let Some(browser) = self.file_browser.as_mut() {
            browser.error = None;
            browser.status = Some(format!("已加入上传队列 · {added} 个文件"));
        }
        cx.notify();
        self.start_next_upload(cx);
    }

    pub(super) fn start_next_upload(&mut self, cx: &mut Context<Self>) {
        if self
            .file_browser
            .as_ref()
            .is_some_and(|browser| browser.active_upload.is_some())
        {
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        if browser.loading {
            return;
        }
        let Some(index) = browser
            .uploads
            .iter()
            .position(|task| matches!(task.status, UploadTaskStatus::Queued))
        else {
            return;
        };
        let task_id = browser.uploads[index].id;
        let node_id = browser.node_id.clone();
        let directory = browser.path.clone();
        let protocol = browser.protocol;
        let local_path = browser.uploads[index].local_path.clone();
        let local_name = browser.uploads[index].local_name.clone();
        let remote_path = browser.uploads[index].remote_path.clone();
        let progress = Arc::clone(&browser.uploads[index].progress);
        let cancel = CancellationToken::new();
        {
            let task = &mut browser.uploads[index];
            task.cancel = cancel.clone();
            task.status = UploadTaskStatus::Uploading;
            if let Ok(mut state) = task.progress.lock() {
                state.sent = 0;
            }
        }
        browser.active_upload = Some(task_id);
        browser.status = Some(format!("正在上传 {local_name}…"));
        self.model.activity = format!("正在上传 {local_name} → {remote_path}");
        cx.notify();

        let worker_progress = Arc::clone(&progress);
        let task_node_id = node_id.clone();
        let task_local = local_path.clone();
        let task_remote = remote_path.clone();
        let worker = cx.background_executor().spawn(async move {
            match protocol {
                MachineProtocol::Ftp | MachineProtocol::Ftps => runtime
                    .upload_ftp_file_blocking(&task_node_id, &task_local, &task_remote, cancel)
                    .map(|uploaded| orbit_runtime::UploadedFile {
                        remote_path: uploaded.remote_path,
                        bytes: uploaded.bytes,
                    }),
                MachineProtocol::Ssh => runtime.upload_sftp_file_blocking(
                    &task_node_id,
                    &task_local,
                    &task_remote,
                    cancel,
                    move |sent, total| {
                        if let Ok(mut state) = worker_progress.lock() {
                            state.sent = sent;
                            if total.is_some() {
                                state.total = total;
                            }
                        }
                    },
                ),
                MachineProtocol::Telnet => Err(RuntimeError::InvalidArgument(
                    "Telnet 不支持文件上传".to_owned(),
                )),
            }
        });

        let done_node = node_id.clone();
        let done_local = local_name.clone();
        let done_dir = directory.clone();
        cx.spawn(async move |this, cx| {
            let result = worker.await;
            let _ = this.update(cx, |this, cx| {
                let mut refresh_directory = None;
                let has_more_queued;
                let outcome = {
                    let Some(browser) = this.file_browser.as_mut() else {
                        return;
                    };
                    if browser.node_id != done_node || browser.active_upload != Some(task_id) {
                        return;
                    }
                    browser.active_upload = None;
                    if let Some(task) = browser.uploads.iter_mut().find(|task| task.id == task_id) {
                        match result {
                            Ok(uploaded) => {
                                if let Ok(mut state) = task.progress.lock() {
                                    state.sent = uploaded.bytes;
                                }
                                task.status = UploadTaskStatus::Done {
                                    bytes: uploaded.bytes,
                                };
                            }
                            Err(error) if error.code() == "SSH_ABORTED" => {
                                task.status = UploadTaskStatus::Cancelled;
                            }
                            Err(error) => {
                                task.status = UploadTaskStatus::Failed(format!(
                                    "上传失败 ({}): {error}",
                                    error.code()
                                ));
                            }
                        }
                    }
                    let (completed, failed) = upload_queue_counts(browser);
                    has_more_queued = browser
                        .uploads
                        .iter()
                        .any(|task| matches!(task.status, UploadTaskStatus::Queued));
                    if completed > 0 && browser.path == done_dir {
                        refresh_directory = Some((done_node.clone(), done_dir.clone()));
                    }
                    if has_more_queued {
                        format!("已上传 {done_local} · 队列继续…")
                    } else {
                        format!("上传队列：{completed} 完成 · {failed} 失败")
                    }
                };
                this.model.activity = outcome.clone();
                if let Some((node_id, directory)) = refresh_directory {
                    this.load_files_directory(node_id, directory, cx);
                }
                if has_more_queued {
                    this.start_next_upload(cx);
                } else {
                    if let Some(browser) = this.file_browser.as_mut() {
                        browser.status = Some(outcome);
                    }
                    cx.notify();
                }
            });
        })
        .detach();

        let poll_node = node_id;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let Ok(active) = this.update(cx, |this, cx| {
                    let active = this.file_browser.as_ref().is_some_and(|browser| {
                        browser.node_id == poll_node && browser.active_upload == Some(task_id)
                    });
                    if active {
                        cx.notify();
                    }
                    active
                }) else {
                    break;
                };
                if !active {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn cancel_upload_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        let mut advance = false;
        {
            let Some(browser) = self.file_browser.as_mut() else {
                return;
            };
            let Some(task) = browser.uploads.iter_mut().find(|task| task.id == task_id) else {
                return;
            };
            match &task.status {
                UploadTaskStatus::Uploading => {
                    let name = task.local_name.clone();
                    task.cancel.cancel();
                    browser.status = Some(format!("正在取消上传 {name}…"));
                }
                UploadTaskStatus::Queued => {
                    task.status = UploadTaskStatus::Cancelled;
                    advance = true;
                }
                _ => return,
            }
        }
        if advance {
            self.start_next_upload(cx);
        }
        cx.notify();
    }

    pub(super) fn retry_upload_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        {
            let Some(browser) = self.file_browser.as_mut() else {
                return;
            };
            let Some(task) = browser.uploads.iter_mut().find(|task| task.id == task_id) else {
                return;
            };
            if !matches!(
                task.status,
                UploadTaskStatus::Failed(_) | UploadTaskStatus::Cancelled
            ) {
                return;
            }
            task.status = UploadTaskStatus::Queued;
            task.cancel = CancellationToken::new();
            if let Ok(mut state) = task.progress.lock() {
                state.sent = 0;
            }
            browser.status = Some(format!("已重新排队 {}", task.local_name));
        }
        cx.notify();
        self.start_next_upload(cx);
    }

    pub(super) fn dismiss_upload_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_mut() else {
            return;
        };
        browser.uploads.retain(|task| {
            task.id != task_id
                || matches!(
                    task.status,
                    UploadTaskStatus::Uploading | UploadTaskStatus::Queued
                )
        });
        if browser.uploads.is_empty() {
            browser.status = None;
        }
        cx.notify();
    }

    pub(super) fn open_new_folder_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("文件夹名称"));
        input.update(cx, |state, cx| state.focus(window, cx));
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = Some(FileAction::NewFolder {
                input,
                error: None,
                busy: false,
            });
        }
        cx.notify();
    }

    pub(super) fn begin_rename_entry(
        &mut self,
        entry: SftpEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("新名称"));
        input.update(cx, |state, cx| {
            state.set_value(entry.name.clone(), window, cx);
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = Some(FileAction::Rename {
                entry,
                input,
                error: None,
                busy: false,
            });
        }
        cx.notify();
    }

    pub(super) fn begin_permissions_entry(
        &mut self,
        entry: SftpEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.protocol != MachineProtocol::Ssh {
            self.model.activity = "FTP/FTPS 不提供 POSIX 权限修改".to_owned();
            cx.notify();
            return;
        }
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("权限模式，例如 0644"));
        let initial = entry
            .permissions
            .map(|mode| format!("{:04o}", mode & 0o7777))
            .unwrap_or_else(|| {
                if entry.is_dir {
                    "0755".to_owned()
                } else {
                    "0644".to_owned()
                }
            });
        input.update(cx, |state, cx| {
            state.set_value(initial, window, cx);
            state.focus(window, cx);
        });
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = Some(FileAction::Permissions {
                entry,
                input,
                error: None,
                busy: false,
            });
        }
        cx.notify();
    }

    pub(super) fn request_delete_entry(&mut self, entry: SftpEntry, cx: &mut Context<Self>) {
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading || browser.file_action.is_some() {
            return;
        }
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = Some(FileAction::Delete {
                entry,
                recursive: false,
                error: None,
                busy: false,
            });
        }
        cx.notify();
    }

    pub(super) fn cancel_file_action(&mut self, cx: &mut Context<Self>) {
        if let Some(browser) = self.file_browser.as_mut() {
            browser.file_action = None;
        }
        cx.notify();
    }

    pub(super) fn set_file_action_error(&mut self, message: &str) {
        if let Some(action) = self
            .file_browser
            .as_mut()
            .and_then(|browser| browser.file_action.as_mut())
        {
            match action {
                FileAction::NewFolder { error, busy, .. }
                | FileAction::Rename { error, busy, .. }
                | FileAction::Permissions { error, busy, .. }
                | FileAction::Delete { error, busy, .. } => {
                    *busy = false;
                    *error = Some(message.to_owned());
                }
            }
        }
    }

    pub(super) fn confirm_file_action(&mut self, cx: &mut Context<Self>) {
        enum FileOp {
            CreateDir { target: String },
            Rename { old_path: String, target: String },
            Permissions { path: String, mode: u32 },
            Delete { path: String, recursive: bool },
        }

        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(browser) = self.file_browser.as_ref() else {
            return;
        };
        if browser.loading {
            return;
        }
        let node_id = browser.node_id.clone();
        let base_dir = browser.path.clone();
        let protocol = browser.protocol;
        let planned = match browser.file_action.as_ref() {
            None => return,
            Some(FileAction::NewFolder { input, busy, .. }) => {
                if *busy {
                    return;
                }
                let name = input.read(cx).value().trim().to_owned();
                match validate_entry_name(&name) {
                    Some(name) => Ok(FileOp::CreateDir {
                        target: join_remote_path(&base_dir, &name),
                    }),
                    None => Err("名称无效：不能为空，且不能包含 / 或 .."),
                }
            }
            Some(FileAction::Rename {
                entry, input, busy, ..
            }) => {
                if *busy {
                    return;
                }
                let name = input.read(cx).value().trim().to_owned();
                match validate_entry_name(&name) {
                    Some(name) if name == entry.name => Err("名称未变化"),
                    Some(name) => Ok(FileOp::Rename {
                        old_path: entry.path.clone(),
                        target: join_remote_path(&base_dir, &name),
                    }),
                    None => Err("名称无效：不能为空，且不能包含 / 或 .."),
                }
            }
            Some(FileAction::Permissions {
                entry, input, busy, ..
            }) => {
                if *busy {
                    return;
                }
                if protocol != MachineProtocol::Ssh {
                    Err("FTP/FTPS 不支持 POSIX 权限修改")
                } else {
                    match parse_permission_mode(&input.read(cx).value()) {
                        Some(mode) => Ok(FileOp::Permissions {
                            path: entry.path.clone(),
                            mode,
                        }),
                        None => Err("权限模式无效：请输入 3-4 位八进制数，例如 0644"),
                    }
                }
            }
            Some(FileAction::Delete {
                entry,
                recursive,
                busy,
                ..
            }) => {
                if *busy {
                    return;
                }
                Ok(FileOp::Delete {
                    path: entry.path.clone(),
                    recursive: *recursive,
                })
            }
        };
        let op = match planned {
            Ok(op) => op,
            Err(message) => {
                self.set_file_action_error(message);
                cx.notify();
                return;
            }
        };
        match self
            .file_browser
            .as_mut()
            .and_then(|browser| browser.file_action.as_mut())
        {
            Some(FileAction::NewFolder { busy, error, .. })
            | Some(FileAction::Rename { busy, error, .. })
            | Some(FileAction::Permissions { busy, error, .. })
            | Some(FileAction::Delete { busy, error, .. }) => {
                *busy = true;
                *error = None;
            }
            None => return,
        }

        let (activity, task) = match op {
            FileOp::CreateDir { target } => {
                let task_node = node_id.clone();
                let task_target = target.clone();
                (
                    format!("正在创建文件夹 {target}…"),
                    cx.background_executor().spawn(async move {
                        match protocol {
                            MachineProtocol::Ftp | MachineProtocol::Ftps => runtime
                                .make_ftp_directory_blocking(&task_node, &task_target)
                                .map(|_| ()),
                            MachineProtocol::Ssh => runtime
                                .create_sftp_directory_blocking(&task_node, &task_target)
                                .map(|_| ()),
                            MachineProtocol::Telnet => Err(RuntimeError::InvalidArgument(
                                "Telnet 不支持创建目录".to_owned(),
                            )),
                        }
                    }),
                )
            }
            FileOp::Rename { old_path, target } => {
                let task_node = node_id.clone();
                let task_target = target.clone();
                (
                    format!("正在重命名为 {target}…"),
                    cx.background_executor().spawn(async move {
                        match protocol {
                            MachineProtocol::Ftp | MachineProtocol::Ftps => runtime
                                .rename_ftp_entry_blocking(&task_node, &old_path, &task_target)
                                .map(|_| ()),
                            MachineProtocol::Ssh => runtime
                                .rename_sftp_entry_blocking(&task_node, &old_path, &task_target)
                                .map(|_| ()),
                            MachineProtocol::Telnet => Err(RuntimeError::InvalidArgument(
                                "Telnet 不支持重命名".to_owned(),
                            )),
                        }
                    }),
                )
            }
            FileOp::Permissions { path, mode } => {
                let task_node = node_id.clone();
                (
                    format!("正在将 {path} 的权限改为 {mode:04o}…"),
                    cx.background_executor().spawn(async move {
                        if protocol != MachineProtocol::Ssh {
                            return Err(RuntimeError::InvalidArgument(
                                "FTP/FTPS 不支持 POSIX 权限修改".to_owned(),
                            ));
                        }
                        runtime.set_sftp_permissions_blocking(&task_node, &path, mode)
                    }),
                )
            }
            FileOp::Delete { path, recursive } => {
                let task_node = node_id.clone();
                let activity =
                    if protocol == MachineProtocol::Ftp || protocol == MachineProtocol::Ftps {
                        if recursive {
                            format!("正在递归删除 FTP 项目 {path}…")
                        } else {
                            format!("正在删除 FTP 项目 {path}…")
                        }
                    } else {
                        format!("正在删除 {path}…")
                    };
                (
                    activity,
                    cx.background_executor().spawn(async move {
                        match protocol {
                            MachineProtocol::Ftp | MachineProtocol::Ftps => runtime
                                .remove_ftp_entry_blocking(&task_node, &path, recursive)
                                .map(|_| ()),
                            MachineProtocol::Ssh => {
                                runtime.delete_sftp_entry_blocking(&task_node, &path)
                            }
                            MachineProtocol::Telnet => Err(RuntimeError::InvalidArgument(
                                "Telnet 不支持删除文件".to_owned(),
                            )),
                        }
                    }),
                )
            }
        };
        self.model.activity = activity;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_file_action(node_id, base_dir, result, cx);
            });
        })
        .detach();
    }

    pub(super) fn finish_file_action(
        &mut self,
        node_id: String,
        directory: String,
        result: Result<(), RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let mut done_message: Option<String> = None;
        {
            let Some(browser) = self.file_browser.as_mut() else {
                return;
            };
            if browser.node_id != node_id {
                return;
            }
            match result {
                Ok(()) => {
                    let label = match browser.file_action.as_ref() {
                        Some(FileAction::NewFolder { input, .. }) => {
                            format!("已创建文件夹 {}", input.read(cx).value().trim())
                        }
                        Some(FileAction::Rename { input, .. }) => {
                            format!("已重命名为 {}", input.read(cx).value().trim())
                        }
                        Some(FileAction::Permissions { input, .. }) => {
                            format!(
                                "已更新权限为 {}",
                                parse_permission_mode(&input.read(cx).value())
                                    .map(|mode| format!("{mode:04o}"))
                                    .unwrap_or_else(|| input.read(cx).value().trim().to_owned())
                            )
                        }
                        Some(FileAction::Delete { entry, .. }) => {
                            format!("已删除 {}", entry.name)
                        }
                        None => return,
                    };
                    browser.file_action = None;
                    browser.error = None;
                    browser.status = Some(label.clone());
                    done_message = Some(label);
                }
                Err(error) => {
                    let message = if error.code() == "SFTP_CONFLICT" {
                        format!("操作冲突：{error}")
                    } else {
                        format!("操作失败 ({}): {error}", error.code())
                    };
                    match browser.file_action.as_mut() {
                        Some(FileAction::NewFolder { error, busy, .. })
                        | Some(FileAction::Rename { error, busy, .. })
                        | Some(FileAction::Permissions { error, busy, .. })
                        | Some(FileAction::Delete { error, busy, .. }) => {
                            *busy = false;
                            *error = Some(message);
                        }
                        None => {}
                    }
                }
            }
        }
        if let Some(message) = done_message {
            self.model.activity = message;
            self.load_files_directory(node_id, directory, cx);
        }
        cx.notify();
    }

    pub(super) fn files_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected().cloned();
        let online = selected.as_ref().is_some_and(NodeSummary::is_online);
        let selected_protocol = selected
            .as_ref()
            .map(|node| node.protocol)
            .unwrap_or(MachineProtocol::Ssh);
        let runtime_open = self.is_runtime_open();
        let browser_for_node = |browser: &FileBrowser| {
            selected
                .as_ref()
                .is_some_and(|node| node.id == browser.node_id)
        };
        let browser = self
            .file_browser
            .as_ref()
            .filter(|browser| browser_for_node(browser));
        let left_browser = self
            .file_browser_for_side(FilePaneSide::Left)
            .filter(|browser| browser_for_node(browser));
        let split_visible = self.file_workspace.split_visible();
        let right_browser = split_visible
            .then(|| self.file_browser_for_side(FilePaneSide::Right))
            .flatten()
            .filter(|browser| browser_for_node(browser));
        let editor = self.file_editor.as_ref().filter(|editor| {
            selected
                .as_ref()
                .is_some_and(|node| node.id == editor.node_id)
        });
        let hex_viewer = self.hex_viewer.as_ref().filter(|viewer| {
            selected
                .as_ref()
                .is_some_and(|node| node.id == viewer.node_id)
        });

        let locked = match selected.as_ref() {
            None => Some(gate_panel(
                "未选择节点",
                "请先在主机页选择一个节点后再浏览远程文件。",
                IconName::FolderOpen,
            )),
            Some(node) if !online => Some(gate_panel(
                "节点离线 · 文件工作台已锁定",
                if node.protocol == MachineProtocol::Ssh {
                    "当前节点处于离线状态，无法建立 SFTP 会话。返回主机页可切换节点。"
                } else {
                    "当前节点处于离线状态，无法建立文件传输会话。返回主机页可恢复在线。"
                },
                IconName::Lock,
            )),
            Some(node) if !node.supports_files() => Some(
                div()
                    .id("files-protocol-gate")
                    .size_full()
                    .child(gate_panel(
                        "Telnet 不支持文件工作台",
                        "Telnet 节点仅提供交互文本终端；请返回终端页连接，或选择 SSH/FTP/FTPS 节点。",
                        IconName::SquareTerminal,
                    ))
                    .test_support()
                    .into_any_element(),
            ),
            _ => None,
        };

        let is_locked = locked.is_some();
        let main = if let Some(panel) = locked {
            panel
        } else if !runtime_open {
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .h_full()
                .overflow_hidden()
                .child(files_pane_header(selected.as_ref(), "预览"))
                .child(
                    v_flex()
                        .flex_1()
                        .min_h(px(0.))
                        .p(px(20.))
                        .gap(px(12.))
                        .overflow_hidden()
                        .when(selected_protocol == MachineProtocol::Ssh, |this| this.child(
                            h_flex().justify_end().child(
                                Button::new("files-tools")
                                    .outline()
                                    .h(px(30.))
                                    .px(px(11.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_file_tools_preview(window, cx);
                                    }))
                                    .label("文件工具"),
                            ),
                        ))
                        .child(notice_banner(
                            theme::warning(),
                            IconName::Info,
                            match selected_protocol {
                                MachineProtocol::Ssh => "预览数据：连接真实工作区后，这里将通过 SFTP 加载远端目录，并支持上传、在线编辑文本文件与下载后用本机应用打开。",
                                MachineProtocol::Ftp => "FTP 预览：连接真实工作区后可通过明文 FTP 浏览目录、上传/下载、新建目录、重命名和删除；不提供在线编辑、权限、搜索或归档。",
                                MachineProtocol::Ftps => "FTPS 预览：连接真实工作区后可通过显式 AUTH TLS 浏览目录与传输文件；不提供在线编辑、权限、搜索或归档。",
                                MachineProtocol::Telnet => "Telnet 不支持文件工作台。",
                            },
                        ))
                        .child(self.files_workspace_hint(
                            selected.as_ref(),
                            browser.map(|browser| browser.path.as_str()),
                        )),
                )
                .into_any_element()
        } else if let Some(editor) = editor {
            self.file_editor_body(editor, cx)
        } else if let Some(viewer) = hex_viewer {
            self.hex_viewer_body(viewer, cx)
        } else if split_visible {
            if let Some(right_browser) = right_browser {
                self.files_browser_body(right_browser, FilePaneSide::Right, cx)
            } else if let Some(browser) = browser {
                self.files_workspace_hint(selected.as_ref(), Some(browser.path.as_str()))
            } else {
                gate_panel("右侧窗格未就绪", "请刷新目录后重试。", IconName::FolderOpen)
            }
        } else if let Some(browser) = browser {
            let pane_mode = if browser.protocol == MachineProtocol::Ssh {
                "编辑与预览"
            } else {
                "下载与打开"
            };
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .h_full()
                .overflow_hidden()
                .child(files_pane_header(selected.as_ref(), pane_mode))
                .child(self.files_workspace_hint(selected.as_ref(), Some(browser.path.as_str())))
                .into_any_element()
        } else if let Some(node) = selected.as_ref() {
            self.files_ready_panel(node, cx)
        } else {
            gate_panel(
                "未选择节点",
                "请先在主机页选择一个节点后再浏览远程文件。",
                IconName::FolderOpen,
            )
        };

        let panel = if is_locked {
            None
        } else if !runtime_open {
            Some(files_preview_panel(
                selected
                    .as_ref()
                    .map(|node| node.protocol)
                    .unwrap_or(MachineProtocol::Ssh),
            ))
        } else {
            left_browser.map(|browser| self.files_browser_body(browser, FilePaneSide::Left, cx))
        };
        let has_panel = panel.is_some();
        let pane_width = if split_visible { 360.0 } else { 344.0 };

        h_flex()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .h_full()
            .overflow_hidden()
            .bg(theme::canvas())
            .when_some(panel, |this, panel| {
                this.child(
                    v_flex()
                        .w(px(pane_width))
                        .h_full()
                        .flex_shrink_0()
                        .min_h(px(0.))
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(theme::hairline_soft())
                        .child(panel),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .h_full()
                    .overflow_hidden()
                    .when(!has_panel, |this| this.p(px(20.)))
                    .child(main),
            )
            .child(self.session_rail(cx))
            .when_some(self.file_tools_dialog.as_ref(), |this, dialog| {
                this.child(self.file_tools_overlay(dialog, cx))
            })
            .into_any_element()
    }

    pub(super) fn files_workspace_hint(
        &self,
        node: Option<&NodeSummary>,
        browser_path: Option<&str>,
    ) -> AnyElement {
        let mono = "monospace";
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .bg(theme::canvas())
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(icon_tile(IconName::FileText, theme::text_faint(), 46.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_semibold()
                    .text_color(theme::text_body())
                    .child("选择一个文件进行编辑或预览"),
            )
            .child(
                div()
                    .max_w(px(520.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(theme::text_faint())
                    .child(format!(
                        "{} · {}",
                        node.map(|node| node.name.as_str()).unwrap_or("远程主机"),
                        match node.map(|node| node.protocol) {
                            Some(MachineProtocol::Ftp) | Some(MachineProtocol::Ftps) => {
                                "FTP/FTPS 仅支持浏览、上传/下载与目录管理；点击文件将下载并用本机应用打开。"
                            }
                            _ => "点击左侧文本文件在线编辑，二进制文件可切换十六进制预览。",
                        }
                    )),
            )
            .when_some(browser_path, |this, path| {
                this.child(
                    div()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(6.))
                        .bg(theme::surface())
                        .font_family(mono)
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child(if path.is_empty() {
                            "/".to_owned()
                        } else {
                            path.to_owned()
                        }),
                )
            })
            .into_any_element()
    }

    pub(super) fn files_ready_panel(
        &self,
        node: &NodeSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(icon_tile(IconName::FolderOpen, theme::warning(), 48.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(format!("浏览 {} 的文件", node.name)),
            )
            .child(
                div()
                    .max_w(px(430.))
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .child(match node.protocol {
                        MachineProtocol::Ssh => {
                            "通过 SFTP 加载远端目录；可上传本地文件，点击文本文件在内置编辑器打开，其他文件下载后交给系统默认应用打开。"
                        }
                        MachineProtocol::Ftp => {
                            "通过明文 FTP 加载目录；支持上传/下载、新建目录、重命名与删除，点击文件下载后交给系统默认应用打开。"
                        }
                        MachineProtocol::Ftps => {
                            "通过显式 FTPS（AUTH TLS）加载目录；证书和主机名校验通过后支持上传/下载与目录管理。"
                        }
                        MachineProtocol::Telnet => "Telnet 不支持文件工作台。",
                    }),
            )
            .when(node.protocol == MachineProtocol::Ftp, |this| {
                this.child(
                    div()
                        .id("ftp-plaintext-notice")
                        .max_w(px(500.))
                        .child(notice_banner(
                            theme::warning(),
                            IconName::CircleAlert,
                            "FTP 为明文协议，用户名、密码与文件内容不加密；仅在受信任网络使用，或改用 FTPS/SFTP。",
                        ))
                        .test_support(),
                )
            })
            .when(node.protocol == MachineProtocol::Ftps, |this| {
                this.child(
                    div()
                        .id("ftps-security-notice")
                        .max_w(px(500.))
                        .child(notice_banner(
                            theme::accent(),
                            IconName::ShieldCheck,
                            "FTPS 使用显式 AUTH TLS：数据通道启用 TLS，并校验系统信任根、证书有效期与主机名。",
                        ))
                        .test_support(),
                )
            })
            .child(
                Button::new("start-files-browser")
                    .primary()
                    .h(px(34.))
                    .px(px(14.))
                    .rounded(px(8.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_files_for_selected(cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::FolderOpen, 14., theme::primary_ink()))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_semibold()
                                    .text_color(theme::primary_ink())
                                    .child("打开文件工作台"),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn editor_diff_panel(&self, result: &DiffResult) -> AnyElement {
        let too_large = result.limited.as_ref().is_some_and(DiffLimit::is_too_large);
        let header = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .child(theme::icon(IconName::FileText, 12., theme::accent()))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_medium()
                    .text_color(theme::text_body())
                    .child("行级差异 · 打开时 ↔ 当前"),
            )
            .child(div().flex_1())
            .when(result.approximate, |this| {
                this.child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme::warning().opacity(0.14))
                        .text_size(px(9.))
                        .text_color(theme::warning())
                        .child("分块降级"),
                )
            })
            .child(
                div()
                    .id("editor-diff-stats")
                    .text_size(px(10.))
                    .text_color(theme::text_muted())
                    .child(editor_diff_stats(result))
                    .test_support(),
            );
        let content = if too_large {
            div()
                .id("editor-diff-empty")
                .w_full()
                .px(px(10.))
                .py(px(8.))
                .text_size(px(10.))
                .text_color(theme::warning())
                .child("文件超过差异分析上限，已暂停行级差异展示。")
                .test_support()
                .into_any_element()
        } else if !result.has_changes() {
            div()
                .id("editor-diff-empty")
                .w_full()
                .px(px(10.))
                .py(px(8.))
                .text_size(px(10.))
                .text_color(theme::text_faint())
                .child("当前内容与打开时一致，没有差异。")
                .test_support()
                .into_any_element()
        } else {
            div()
                .id("editor-diff-scroll")
                .w_full()
                .max_h(px(170.))
                .px(px(6.))
                .pb(px(6.))
                .overflow_x_scroll()
                .overflow_y_scroll()
                .child(editor_diff_rows(
                    result,
                    "editor-diff-line",
                    EDITOR_DIFF_UI_ROWS,
                ))
                .into_any_element()
        };

        v_flex()
            .id("editor-diff-panel")
            .w_full()
            .flex_shrink_0()
            .gap(px(5.))
            .pt(px(7.))
            .bg(theme::surface_raised())
            .border_t_1()
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(div().px(px(10.)).child(header))
            .when_some(result.limited.as_ref(), |this, limit| {
                this.child(
                    div()
                        .id("editor-diff-notice")
                        .mx(px(10.))
                        .text_size(px(10.))
                        .text_color(theme::warning())
                        .child(limit.message())
                        .test_support(),
                )
            })
            .child(content)
            .test_support()
            .into_any_element()
    }

    pub(super) fn editor_merge_panel(
        &self,
        editor: &FileEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(merge) = editor.merge.as_ref() else {
            return div().into_any_element();
        };
        let remote_ready = merge.remote.is_some() && !merge.loading_remote;
        let too_large = merge
            .merged
            .as_ref()
            .is_some_and(|merged| !merged.has_usable_result());
        let conflicts = merge.merged.as_ref().map_or(0, |merged| merged.conflicts);
        let summary = if merge.loading_remote {
            "正在拉取远端最新内容并计算本地/远端差异…".to_owned()
        } else if merge.error.is_some() {
            "远端内容暂不可用，本地编辑保持不变。".to_owned()
        } else if too_large {
            "文件超过自动合并上限，请选择本地覆盖、采用远端或另存为。".to_owned()
        } else if conflicts > 0 {
            format!("自动合并完成，仍有 {conflicts} 处重叠冲突需要人工检查。")
        } else {
            "双方修改可自动合并，请检查结果后应用到编辑器。".to_owned()
        };
        let load_label = if merge.error.is_some() {
            "重试载入远端"
        } else {
            "重新载入远端"
        };

        let buttons = h_flex()
            .w_full()
            .items_center()
            .gap(px(6.))
            .child(
                Button::new("editor-merge-local")
                    .outline()
                    .h(px(25.))
                    .px(px(9.))
                    .rounded(px(5.))
                    .disabled(!remote_ready)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.resolve_editor_merge_local(window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child("使用本地覆盖"),
                    ),
            )
            .child(
                Button::new("editor-merge-remote")
                    .outline()
                    .h(px(25.))
                    .px(px(9.))
                    .rounded(px(5.))
                    .disabled(!remote_ready)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.resolve_editor_merge_remote(window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child("采用远端"),
                    ),
            )
            .child(
                Button::new("editor-merge-load")
                    .ghost()
                    .h(px(25.))
                    .px(px(9.))
                    .rounded(px(5.))
                    .disabled(merge.loading_remote)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.retry_editor_merge_load(window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_body())
                            .child(load_label),
                    ),
            )
            .child(div().flex_1())
            .child(
                Button::new("editor-merge-apply")
                    .primary()
                    .h(px(25.))
                    .px(px(10.))
                    .rounded(px(5.))
                    .disabled(!remote_ready || too_large || merge.merged.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.apply_editor_merge_result(window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(theme::primary_ink())
                            .child("应用合并结果"),
                    ),
            );

        let content = if merge.loading_remote {
            div()
                .id("editor-merge-loading")
                .w_full()
                .px(px(10.))
                .py(px(10.))
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child("正在读取远端文件，本地编辑已保留并暂时锁定…")
                .test_support()
                .into_any_element()
        } else if let Some(error) = merge.error.as_ref() {
            div()
                .id("editor-merge-error")
                .w_full()
                .px(px(10.))
                .py(px(8.))
                .text_size(px(10.))
                .text_color(theme::danger())
                .child(error.clone())
                .test_support()
                .into_any_element()
        } else if remote_ready {
            let mut sections = Vec::new();
            sections.push(editor_merge_diff_section(
                "本地修改（相对冲突前）",
                &merge.local_diff,
                "editor-merge-local-diff",
            ));
            if let Some(remote_diff) = merge.remote_diff.as_ref() {
                sections.push(editor_merge_diff_section(
                    "远端修改（相对冲突前）",
                    remote_diff,
                    "editor-merge-remote-diff",
                ));
            }
            if let Some(merged) = merge.merged.as_ref() {
                let preview = if merged.has_usable_result() {
                    let lines = merged.content.lines().collect::<Vec<_>>();
                    let truncated = lines.len() > EDITOR_MERGE_PREVIEW_LINES;
                    let mut preview_rows = lines
                        .into_iter()
                        .take(EDITOR_MERGE_PREVIEW_LINES)
                        .enumerate()
                        .map(|(index, line)| {
                            div()
                                .whitespace_nowrap()
                                .child(format!("{:>4}  {line}", index + 1))
                                .into_any_element()
                        })
                        .collect::<Vec<_>>();
                    if merged.content.is_empty() {
                        preview_rows.push(
                            div()
                                .text_color(theme::text_faint())
                                .child("（空合并结果）")
                                .into_any_element(),
                        );
                    }
                    if truncated {
                        preview_rows.push(
                            div()
                                .text_color(theme::text_faint())
                                .child(format!(
                                    "仅预览前 {EDITOR_MERGE_PREVIEW_LINES} 行，应用后可继续查看完整结果"
                                ))
                                .into_any_element(),
                        );
                    }
                    v_flex()
                        .id("editor-merge-preview-scroll")
                        .w_full()
                        .max_h(px(150.))
                        .overflow_x_scroll()
                        .overflow_y_scroll()
                        .font_family("monospace")
                        .text_size(px(10.))
                        .text_color(theme::text_body())
                        .gap(px(1.))
                        .children(preview_rows)
                        .test_support()
                        .into_any_element()
                } else {
                    div()
                        .w_full()
                        .text_size(px(10.))
                        .text_color(theme::warning())
                        .child("未生成自动合并结果；请选择本地覆盖、采用远端或另存为。")
                        .into_any_element()
                };
                sections.push(
                    v_flex()
                        .id("editor-merge-result")
                        .w_full()
                        .gap(px(5.))
                        .p(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::hairline_soft())
                        .bg(theme::surface_inset())
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(theme::text_body())
                                        .child("合并结果预览"),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(if merged.conflicts > 0 {
                                            theme::warning()
                                        } else {
                                            theme::success()
                                        })
                                        .child(if merged.conflicts > 0 {
                                            format!("{} 处冲突标记", merged.conflicts)
                                        } else {
                                            "无冲突".to_owned()
                                        }),
                                ),
                        )
                        .child(preview)
                        .when(merged.approximate, |this| {
                            this.child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::warning())
                                    .child("该结果由分块降级算法生成，请仔细检查。"),
                            )
                        })
                        .test_support()
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child("合并期间编辑器只读；应用或采用某一方后恢复编辑。")
                    .into_any_element(),
            );
            v_flex()
                .w_full()
                .gap(px(7.))
                .children(sections)
                .into_any_element()
        } else {
            div()
                .w_full()
                .text_size(px(10.))
                .text_color(theme::text_muted())
                .child("等待远端内容。")
                .into_any_element()
        };

        v_flex()
            .id("editor-merge-panel")
            .w_full()
            .flex_shrink_0()
            .gap(px(7.))
            .px(px(10.))
            .py(px(9.))
            .bg(theme::warning().opacity(0.06))
            .border_b_1()
            .border_color(theme::warning().opacity(0.24))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(7.))
                    .child(theme::icon(IconName::CircleAlert, 13., theme::warning()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("保存冲突 · 三方合并"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child(summary),
                    ),
            )
            .child(buttons)
            .child(
                v_flex()
                    .id("editor-merge-body")
                    .w_full()
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .child(content),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn file_editor_body(
        &self,
        editor: &FileEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.refresh_editor_diff_cache(cx);
        let current = editor.input.read(cx).value().to_string();
        let dirty = current != editor.original;
        let mono = cx.theme().mono_font_family.clone();
        let can_save = dirty
            && !editor.loading
            && !editor.saving
            && editor.merge.is_none()
            && editor.revision.is_some();
        let cursor = editor.input.read(cx).cursor_position();
        let cursor_label = format!(
            "行 {} · 列 {}",
            cursor.line.saturating_add(1),
            cursor.character.saturating_add(1)
        );
        let merge_panel = if editor.merge.is_some() {
            Some(self.editor_merge_panel(editor, cx))
        } else {
            None
        };
        let diff_panel = if editor.diff_visible {
            let cache = editor.diff_cache.borrow();
            cache
                .as_ref()
                .map(|cache| self.editor_diff_panel(&cache.result))
        } else {
            None
        };

        let header = h_flex()
            .h(px(38.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(theme::icon(IconName::FileText, 14., theme::accent()))
            .child(
                div()
                    .text_size(px(12.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(editor.name.clone()),
            )
            .when(dirty, |this| {
                this.child(
                    div()
                        .id("editor-dirty")
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme::warning().opacity(0.14))
                        .text_size(px(9.))
                        .font_medium()
                        .text_color(theme::warning())
                        .child("未保存")
                        .test_support(),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_family(mono.clone())
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child(editor.path.clone()),
            )
            .when(
                !editor.loading && !editor.saving && editor.conflict,
                |this| {
                    this.child(
                        Button::new("editor-reload")
                            .outline()
                            .h(px(26.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_file_editor(window, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child("重新加载"),
                            ),
                    )
                },
            )
            .child(
                Button::new("editor-save-as")
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .disabled(
                        editor.loading
                            || editor.saving
                            || editor.save_as.is_some()
                            || editor.revision.is_none(),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_editor_save_as(window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child("另存为"),
                    ),
            )
            .child(
                Button::new("editor-find-replace")
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .disabled(editor.loading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(editor) = this.file_editor.as_ref() {
                            let input = editor.input.clone();
                            input.update(cx, |state, cx| state.open_search(true, cx));
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child("查找替换"),
                    ),
            )
            .child(
                Button::new("editor-diff-toggle")
                    .outline()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .disabled(editor.loading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_editor_diff(cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(if editor.diff_visible {
                                "关闭差异"
                            } else {
                                "差异"
                            }),
                    ),
            )
            .child(
                Button::new("editor-go-to-line")
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .disabled(editor.loading || editor.revision.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_editor_goto_line(window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child("跳转行"),
                    ),
            )
            .child(
                Button::new("editor-save")
                    .outline()
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .disabled(!can_save)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.save_file_editor(window, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(theme::icon(IconName::Save, 12., theme::text_body()))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child(if editor.saving {
                                        "保存中…"
                                    } else {
                                        "保存"
                                    }),
                            ),
                    ),
            )
            .child(
                Button::new("editor-close")
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .on_click(cx.listener(|this, _, _, cx| this.request_close_file_editor(cx)))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(theme::icon(IconName::X, 12., theme::text_muted()))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_body())
                                    .child("关闭"),
                            ),
                    ),
            );

        let body = if editor.loading {
            gate_panel(
                "正在打开文本文件…",
                "通过 SFTP 读取远端文件内容（最大 1 MiB，支持 UTF-8 / UTF-16 / GBK 文本）。",
                IconName::FileText,
            )
        } else if let Some(error) = &editor.error
            && editor.revision.is_none()
        {
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .rounded(px(10.))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::surface())
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(icon_tile(IconName::CircleAlert, theme::danger(), 44.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("无法打开文本文件"),
                )
                .child(
                    div()
                        .max_w(px(460.))
                        .text_center()
                        .text_size(px(10.5))
                        .text_color(theme::danger())
                        .child(error.clone()),
                )
                .child(
                    Button::new("editor-retry")
                        .outline()
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reload_file_editor(window, cx);
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(theme::icon(IconName::RefreshCw, 12., theme::text_body()))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_medium()
                                        .text_color(theme::text_body())
                                        .child("重试"),
                                ),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .id("file-editor")
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .p(px(10.))
                .child(
                    Editor::new(&editor.input)
                        .appearance(false)
                        .bordered(false)
                        .h(relative(1.)),
                )
                .test_support()
                .into_any_element()
        };

        let status_line = if editor.saving {
            "正在保存…".to_owned()
        } else if dirty {
            "有未保存的修改".to_owned()
        } else {
            editor.status.clone().unwrap_or_default()
        };

        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .overflow_hidden()
            .child(header)
            .when_some(editor.save_as.as_ref(), |this, save_as| {
                this.child(
                    v_flex()
                        .w_full()
                        .flex_shrink_0()
                        .gap(px(6.))
                        .px(px(10.))
                        .py(px(8.))
                        .bg(theme::surface_raised())
                        .border_b_1()
                        .border_color(theme::hairline_soft())
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(theme::text_muted())
                                        .child("另存为"),
                                )
                                .child(
                                    Input::new(&save_as.input)
                                        .id("editor-save-as-input")
                                        .w_full(),
                                )
                                .child(
                                    Button::new("editor-save-as-confirm")
                                        .outline()
                                        .h(px(26.))
                                        .px(px(9.))
                                        .rounded(px(6.))
                                        .disabled(save_as.saving)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_editor_save_as(window, cx);
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_medium()
                                                .text_color(theme::text_body())
                                                .child(if save_as.saving {
                                                    "保存中…"
                                                } else {
                                                    "保存"
                                                }),
                                        ),
                                )
                                .child(
                                    Button::new("editor-save-as-cancel")
                                        .ghost()
                                        .h(px(26.))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_editor_save_as(window, cx);
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(theme::text_body())
                                                .child("取消"),
                                        ),
                                ),
                        )
                        .when_some(save_as.error.clone(), |this, error| {
                            this.child(
                                div()
                                    .id("editor-save-as-error")
                                    .w_full()
                                    .text_size(px(10.))
                                    .text_color(theme::danger())
                                    .child(error)
                                    .test_support(),
                            )
                        }),
                )
            })
            .when_some(editor.goto_line.as_ref(), |this, goto_line| {
                this.child(
                    v_flex()
                        .id("editor-goto-line")
                        .w_full()
                        .flex_shrink_0()
                        .gap(px(5.))
                        .px(px(10.))
                        .py(px(8.))
                        .bg(theme::surface_raised())
                        .border_b_1()
                        .border_color(theme::hairline_soft())
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(theme::text_muted())
                                        .child("跳转到行"),
                                )
                                .child(
                                    Input::new(&goto_line.input)
                                        .id("editor-goto-line-input")
                                        .w(px(130.)),
                                )
                                .child(
                                    Button::new("editor-goto-line-confirm")
                                        .outline()
                                        .h(px(25.))
                                        .px(px(9.))
                                        .rounded(px(5.))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_editor_goto_line(window, cx);
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .font_medium()
                                                .text_color(theme::text_body())
                                                .child("跳转"),
                                        ),
                                )
                                .child(
                                    Button::new("editor-goto-line-cancel")
                                        .ghost()
                                        .h(px(25.))
                                        .px(px(8.))
                                        .rounded(px(5.))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_editor_goto_line(window, cx);
                                        }))
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme::text_muted())
                                                .child("取消"),
                                        ),
                                ),
                        )
                        .when_some(goto_line.error.clone(), |this, error| {
                            this.child(
                                div()
                                    .id("editor-goto-line-error")
                                    .w_full()
                                    .text_size(px(10.))
                                    .text_color(theme::danger())
                                    .child(error)
                                    .test_support(),
                            )
                        })
                        .test_support(),
                )
            })
            .when_some(merge_panel, |this, panel| this.child(panel))
            .child(body)
            .when_some(diff_panel, |this, panel| this.child(panel))
            .when(
                !editor.loading && editor.revision.is_some() && editor.error.is_some(),
                |this| {
                    this.child(
                        div()
                            .id("editor-error")
                            .w_full()
                            .flex_shrink_0()
                            .border_t_1()
                            .border_color(theme::danger().opacity(0.22))
                            .p(px(7.))
                            .child(notice_banner(
                                theme::danger(),
                                IconName::CircleAlert,
                                editor.error.clone().unwrap_or_default(),
                            ))
                            .test_support(),
                    )
                },
            )
            .when(editor.confirm_close, |this| {
                this.child(
                    h_flex()
                        .id("editor-close-confirm")
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .bg(theme::warning().opacity(0.08))
                        .border_t_1()
                        .border_color(theme::warning().opacity(0.22))
                        .child(theme::icon(IconName::CircleAlert, 12., theme::warning()))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(10.5))
                                .text_color(theme::warning())
                                .child("有未保存的修改，关闭将丢弃这些修改。"),
                        )
                        .child(
                            Button::new("editor-keep-editing")
                                .ghost()
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_close_file_editor(cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme::text_body())
                                        .child("继续编辑"),
                                ),
                        )
                        .child(
                            Button::new("editor-discard")
                                .outline()
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.discard_file_editor(cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .font_medium()
                                        .text_color(theme::text_body())
                                        .child("放弃修改并关闭"),
                                ),
                        )
                        .test_support(),
                )
            })
            .child(
                h_flex()
                    .h(px(28.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(8.))
                    .items_center()
                    .border_t_1()
                    .border_color(theme::hairline_soft())
                    .bg(theme::sidebar())
                    .child(theme::icon(IconName::FileText, 11., theme::text_faint()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(if editor.error.is_some() {
                                theme::danger()
                            } else {
                                theme::text_faint()
                            })
                            .child(status_line),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(cursor_label),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(format!(
                                "{} · {}",
                                editor.encoding.label(),
                                editor.line_ending.label()
                            )),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn hex_viewer_body(&self, viewer: &HexViewer, cx: &mut Context<Self>) -> AnyElement {
        let detail = viewer
            .preview
            .as_ref()
            .map(|preview| {
                format!(
                    "{} · {}",
                    format_size(preview.total_size),
                    if preview.truncated {
                        format!("显示前 {} 字节", preview.bytes.len())
                    } else {
                        format!("{} 字节", preview.bytes.len())
                    }
                )
            })
            .unwrap_or_else(|| "只读十六进制预览".to_owned());
        let header = h_flex()
            .h(px(38.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(theme::icon(IconName::FileText, 14., theme::accent()))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(viewer.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child(viewer.path.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child(detail),
            )
            .child(
                Button::new("hex-download")
                    .outline()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .on_click(cx.listener(|this, _, _, cx| this.download_hex_viewer_file(cx)))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child("下载并打开"),
                    ),
            )
            .child(
                Button::new("hex-close")
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .on_click(cx.listener(|this, _, _, cx| this.close_hex_viewer(cx)))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child("关闭"),
                    ),
            );

        let body = if viewer.loading {
            gate_panel(
                "正在读取十六进制预览…",
                "只读取文件开头 4 KiB，不修改远端文件。",
                IconName::FileText,
            )
        } else if let Some(error) = &viewer.error {
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(icon_tile(IconName::CircleAlert, theme::danger(), 42.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("无法读取十六进制预览"),
                )
                .child(
                    div()
                        .max_w(px(460.))
                        .text_center()
                        .text_size(px(10.5))
                        .text_color(theme::danger())
                        .child(error.clone()),
                )
                .child(
                    Button::new("hex-retry")
                        .outline()
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .on_click(cx.listener(|this, _, _, cx| this.retry_hex_viewer(cx)))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme::text_body())
                                .child("重试"),
                        ),
                )
                .into_any_element()
        } else if let Some(preview) = &viewer.preview {
            let mono = cx.theme().mono_font_family.clone();
            if preview.bytes.is_empty() {
                gate_panel("文件为空", "没有可显示的字节。", IconName::FileText)
            } else {
                let rows = preview
                    .bytes
                    .chunks(16)
                    .enumerate()
                    .map(|(row, chunk)| {
                        let offset = row * 16;
                        let hex = chunk
                            .iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        let ascii = chunk
                            .iter()
                            .map(|byte| {
                                if byte.is_ascii_graphic() || *byte == b' ' {
                                    *byte as char
                                } else {
                                    '.'
                                }
                            })
                            .collect::<String>();
                        h_flex()
                            .w_full()
                            .h(px(18.))
                            .flex_shrink_0()
                            .gap(px(14.))
                            .font_family(mono.clone())
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child(
                                div()
                                    .w(px(72.))
                                    .flex_shrink_0()
                                    .text_color(theme::accent())
                                    .child(format!("{offset:08x}")),
                            )
                            .child(div().w(px(380.)).flex_shrink_0().child(hex))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .whitespace_nowrap()
                                    .child(ascii),
                            )
                            .into_any_element()
                    })
                    .collect::<Vec<_>>();
                v_flex()
                    .id("hex-dump")
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(12.))
                    .py(px(8.))
                    .children(rows)
                    .test_support()
                    .into_any_element()
            }
        } else {
            gate_panel("没有预览数据", "请重新加载文件。", IconName::FileText)
        };

        v_flex()
            .id("hex-viewer")
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .overflow_hidden()
            .child(header)
            .child(body)
            .test_support()
            .into_any_element()
    }

    pub(super) fn upload_queue_panel(
        &self,
        browser: &FileBrowser,
        pane: FilePaneSide,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let uploading = browser
            .uploads
            .iter()
            .filter(|task| matches!(task.status, UploadTaskStatus::Uploading))
            .count();
        let queued = browser
            .uploads
            .iter()
            .filter(|task| matches!(task.status, UploadTaskStatus::Queued))
            .count();
        let (completed, failed) = upload_queue_counts(browser);
        let cancelled = browser
            .uploads
            .iter()
            .filter(|task| matches!(task.status, UploadTaskStatus::Cancelled))
            .count();
        let mut summary = format!(
            "传输队列 · {uploading} 上传中 · {queued} 排队 · {completed} 完成 · {failed} 失败"
        );
        if cancelled > 0 {
            summary.push_str(&format!(" · {cancelled} 已取消"));
        }
        let is_sftp = browser.protocol == MachineProtocol::Ssh;

        let active_ratio = is_sftp
            .then(|| {
                browser
                    .active_upload
                    .and_then(|id| browser.uploads.iter().find(|task| task.id == id))
                    .and_then(|task| {
                        let (sent, total) = task
                            .progress
                            .lock()
                            .map(|progress| (progress.sent, progress.total))
                            .unwrap_or((0, None));
                        let total = total?;
                        (total > 0).then(|| (sent as f64 / total as f64).clamp(0., 1.) as f32)
                    })
            })
            .flatten();

        let rows = browser
            .uploads
            .iter()
            .rev()
            .map(|task| {
                let (icon, tone, label) = match &task.status {
                    UploadTaskStatus::Queued => (
                        IconName::Clock,
                        theme::text_faint(),
                        format!("排队中 · {}", task.local_name),
                    ),
                    UploadTaskStatus::Uploading => {
                        let (sent, total) = task
                            .progress
                            .lock()
                            .map(|progress| (progress.sent, progress.total))
                            .unwrap_or((0, None));
                        let percent = total.and_then(|total| {
                            (total > 0).then(|| {
                                ((sent as f64 / total as f64) * 100.).clamp(0., 100.) as f32
                            })
                        });
                        (
                            IconName::Upload,
                            theme::accent(),
                            if is_sftp {
                                upload_status_label(&task.local_name, sent, total, percent)
                            } else {
                                format!("正在上传 {} · 进行中（FTP 无进度回调）", task.local_name)
                            },
                        )
                    }
                    UploadTaskStatus::Done { bytes } => (
                        IconName::CircleCheck,
                        theme::success(),
                        format!("已上传 {} · {}", task.local_name, format_size(*bytes)),
                    ),
                    UploadTaskStatus::Failed(message) => (
                        IconName::CircleAlert,
                        theme::danger(),
                        format!("{} · {message}", task.local_name),
                    ),
                    UploadTaskStatus::Cancelled => (
                        IconName::CircleX,
                        theme::text_faint(),
                        format!("已取消 {}", task.local_name),
                    ),
                };
                let task_id = task.id;
                let is_active = matches!(
                    task.status,
                    UploadTaskStatus::Uploading | UploadTaskStatus::Queued
                );
                let can_retry = matches!(
                    task.status,
                    UploadTaskStatus::Failed(_) | UploadTaskStatus::Cancelled
                );
                let cancel_label = if matches!(task.status, UploadTaskStatus::Queued) {
                    "移除"
                } else {
                    "取消"
                };
                h_flex()
                    .id(file_pane_anchor(pane, &format!("upload-task-{task_id}")))
                    .w_full()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(7.))
                    .items_center()
                    .child(theme::icon(icon, 12., tone))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(tone)
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(110.))
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(task.remote_path.clone()),
                    )
                    .when(is_active, |this| {
                        this.child(
                            Button::new(file_pane_anchor(
                                pane,
                                &format!("upload-cancel-{task_id}"),
                            ))
                            .ghost()
                            .h(px(20.))
                            .px(px(6.))
                            .rounded(px(4.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.cancel_upload_task(task_id, cx);
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_body())
                                    .child(cancel_label),
                            ),
                        )
                    })
                    .when(can_retry, |this| {
                        this.child(
                            Button::new(file_pane_anchor(pane, &format!("upload-retry-{task_id}")))
                                .outline()
                                .h(px(20.))
                                .px(px(6.))
                                .rounded(px(4.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.activate_file_pane(pane, cx) {
                                        this.retry_upload_task(task_id, cx);
                                    }
                                }))
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .font_medium()
                                        .text_color(theme::text_body())
                                        .child("重试"),
                                ),
                        )
                    })
                    .when(!is_active, |this| {
                        this.child(
                            Button::new(file_pane_anchor(
                                pane,
                                &format!("upload-dismiss-{task_id}"),
                            ))
                            .ghost()
                            .h(px(20.))
                            .px(px(6.))
                            .rounded(px(4.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.dismiss_upload_task(task_id, cx);
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("移除"),
                            ),
                        )
                    })
                    .test_support()
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        v_flex()
            .id(file_pane_anchor(pane, "upload-queue"))
            .w_full()
            .flex_shrink_0()
            .bg(theme::sidebar())
            .border_t_1()
            .border_color(theme::hairline_soft())
            .test_support()
            .when_some(active_ratio, |this, ratio| {
                this.child(
                    div()
                        .w_full()
                        .h(px(3.))
                        .bg(theme::surface_inset())
                        .child(div().h_full().w(relative(ratio)).bg(theme::accent())),
                )
            })
            .child(
                h_flex()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .items_center()
                    .gap(px(6.))
                    .child(theme::icon(IconName::Upload, 11., theme::text_muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child(summary),
                    ),
            )
            .child(
                v_flex()
                    .id(file_pane_anchor(pane, "upload-queue-list"))
                    .w_full()
                    .max_h(px(132.))
                    .overflow_y_scroll()
                    .py(px(2.))
                    .children(rows)
                    .test_support(),
            )
            .into_any_element()
    }

    pub(super) fn file_action_bar(
        &self,
        action: &FileAction,
        protocol: MachineProtocol,
        pane: FilePaneSide,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (icon, tone, title, confirm_id, cancel_id, confirm_label) = match action {
            FileAction::NewFolder { .. } => (
                IconName::FolderPlus,
                theme::text_muted(),
                "新建文件夹".to_owned(),
                "file-new-folder-confirm",
                "file-new-folder-cancel",
                "创建",
            ),
            FileAction::Rename { entry, .. } => (
                IconName::Pencil,
                theme::text_muted(),
                format!("重命名 {}", entry.name),
                "file-rename-confirm",
                "file-rename-cancel",
                "重命名",
            ),
            FileAction::Permissions { entry, .. } => (
                IconName::ShieldCheck,
                theme::text_muted(),
                format!("修改 {} 的权限", entry.name),
                "file-permissions-confirm",
                "file-permissions-cancel",
                "应用",
            ),
            FileAction::Delete {
                entry, recursive, ..
            } => (
                IconName::Trash,
                theme::danger(),
                format!(
                    "删除{} {}？{}",
                    if entry.is_dir { "文件夹" } else { "文件" },
                    entry.name,
                    if entry.is_dir && protocol != MachineProtocol::Ssh {
                        if *recursive {
                            "（递归删除全部内容，不可撤销）"
                        } else {
                            "（默认仅空目录）"
                        }
                    } else if entry.is_dir {
                        "（仅支持空文件夹）"
                    } else {
                        ""
                    }
                ),
                "file-delete-confirm",
                "file-delete-cancel",
                "删除",
            ),
        };
        let is_delete = matches!(action, FileAction::Delete { .. });
        let (busy, error) = match action {
            FileAction::NewFolder { busy, error, .. }
            | FileAction::Rename { busy, error, .. }
            | FileAction::Permissions { busy, error, .. }
            | FileAction::Delete { busy, error, .. } => (*busy, error.clone()),
        };
        let confirm_id = file_pane_anchor(pane, confirm_id);
        let cancel_id = file_pane_anchor(pane, cancel_id);
        let mut row = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .child(theme::icon(icon, 12., tone))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .font_medium()
                    .text_color(if is_delete {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(title),
            );
        match action {
            FileAction::NewFolder { input, .. } => {
                row = row.child(
                    Input::new(input)
                        .id(file_pane_anchor(pane, "file-new-folder-input"))
                        .w_full(),
                );
            }
            FileAction::Rename { input, .. } => {
                row = row.child(
                    Input::new(input)
                        .id(file_pane_anchor(pane, "file-rename-input"))
                        .w_full(),
                );
            }
            FileAction::Permissions { input, .. } => {
                row = row.child(
                    Input::new(input)
                        .id(file_pane_anchor(pane, "file-permissions-input"))
                        .w_full(),
                );
            }
            FileAction::Delete { .. } => {
                row = row.child(div().flex_1());
            }
        }
        if let FileAction::Delete {
            entry, recursive, ..
        } = action
            && entry.is_dir
            && protocol != MachineProtocol::Ssh
        {
            row = row.child(
                Button::new(file_pane_anchor(pane, "file-delete-recursive-toggle"))
                    .outline()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.activate_file_pane(pane, cx) {
                            return;
                        }
                        if let Some(FileAction::Delete { recursive, .. }) = this
                            .file_browser
                            .as_mut()
                            .and_then(|browser| browser.file_action.as_mut())
                        {
                            *recursive = !*recursive;
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(if *recursive {
                                theme::danger()
                            } else {
                                theme::text_body()
                            })
                            .child(if *recursive {
                                "递归删除：开启"
                            } else {
                                "仅空目录"
                            }),
                    ),
            );
        }
        row = row
            .child(
                Button::new(confirm_id)
                    .when(is_delete, |this| this.danger())
                    .when(!is_delete, |this| this.outline())
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.activate_file_pane(pane, cx) {
                            this.confirm_file_action(cx);
                        }
                    }))
                    .label(confirm_label),
            )
            .child(
                Button::new(cancel_id)
                    .ghost()
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.activate_file_pane(pane, cx) {
                            this.cancel_file_action(cx);
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .child("取消"),
                    ),
            );
        v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(6.))
            .px(px(10.))
            .py(px(8.))
            .bg(theme::surface_raised())
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(row)
            .when_some(error, |this, error| {
                this.child(
                    div()
                        .id(file_pane_anchor(pane, "file-action-error"))
                        .w_full()
                        .text_size(px(10.))
                        .text_color(theme::danger())
                        .child(error)
                        .test_support(),
                )
            })
            .into_any_element()
    }

    pub(super) fn file_navigation_bar(
        &self,
        browser: &FileBrowser,
        pane: FilePaneSide,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bookmarked = browser.bookmarks.iter().any(|path| path == &browser.path);
        let can_up = browser.parent.is_some();
        let path = if browser.path.is_empty() {
            "/".to_owned()
        } else {
            browser.path.clone()
        };
        let bookmarks = browser
            .bookmarks
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>();
        let recent = browser
            .recent_directories
            .iter()
            .filter(|path| *path != &browser.path && !browser.bookmarks.contains(path))
            .take(3)
            .cloned()
            .collect::<Vec<_>>();
        let has_chips = !bookmarks.is_empty() || !recent.is_empty();

        let crumb = h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px(px(8.))
            .gap(px(2.))
            .items_center()
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(
                files_icon_button(file_pane_anchor(pane, "file-up"), IconName::ArrowUp, can_up)
                    .when(can_up, |this| {
                        this.on_click(cx.listener(move |this, _, _, cx| {
                            if this.activate_file_pane(pane, cx) {
                                this.go_up_files(cx);
                            }
                        }))
                    })
                    .test_support(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .px(px(8.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.5))
                    .text_color(theme::text_body())
                    .child(path),
            )
            .child(
                files_icon_button(
                    file_pane_anchor(pane, "files-bookmark-toggle"),
                    if bookmarked {
                        IconName::StarOff
                    } else {
                        IconName::Star
                    },
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.activate_file_pane(pane, cx) {
                        this.toggle_current_directory_bookmark(cx);
                    }
                }))
                .test_support(),
            );

        v_flex()
            .flex_shrink_0()
            .child(crumb)
            .when(has_chips, move |this| {
                this.child(
                    h_flex()
                        .h(px(32.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .gap(px(4.))
                        .items_center()
                        .overflow_hidden()
                        .border_b_1()
                        .border_color(theme::hairline_soft())
                        .when(!bookmarks.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("收藏"),
                            )
                            .children(
                                bookmarks.into_iter().enumerate().map(|(index, path)| {
                                    let target = path.clone();
                                    div()
                                        .id(file_pane_anchor(
                                            pane,
                                            &format!("file-bookmark-{index}"),
                                        ))
                                        .h(px(22.))
                                        .max_w(px(96.))
                                        .px(px(7.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(5.))
                                        .bg(theme::surface())
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::surface_raised()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.activate_file_pane(pane, cx) {
                                                this.open_bookmarked_directory(target.clone(), cx);
                                            }
                                        }))
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(10.5))
                                                .text_color(theme::text_body())
                                                .child(path),
                                        )
                                        .test_support()
                                }),
                            )
                        })
                        .when(!recent.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_faint())
                                    .child("最近"),
                            )
                            .children(
                                recent.into_iter().enumerate().map(|(index, path)| {
                                    let target = path.clone();
                                    div()
                                        .id(file_pane_anchor(pane, &format!("file-recent-{index}")))
                                        .h(px(22.))
                                        .max_w(px(96.))
                                        .px(px(7.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(5.))
                                        .bg(theme::surface())
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::surface_raised()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.activate_file_pane(pane, cx) {
                                                this.open_bookmarked_directory(target.clone(), cx);
                                            }
                                        }))
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(10.5))
                                                .text_color(theme::text_faint())
                                                .child(path),
                                        )
                                        .test_support()
                                }),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    pub(super) fn files_browser_body(
        &self,
        browser: &FileBrowser,
        pane: FilePaneSide,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_state = self.file_workspace.pane_state(pane);
        let selected_count = pane_state.selection.selected_count();
        let batch_busy = self.file_workspace.batch_busy();
        let split_visible = self.file_workspace.split_visible();
        let can_toggle_split = self.file_workspace.supports_split();
        if browser.loading && browser.entries.is_empty() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(icon_tile(IconName::FolderOpen, theme::text_faint(), 42.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme::text_muted())
                        .child("正在读取目录…"),
                )
                .into_any_element();
        }
        if let Some(error) = &browser.error
            && browser.entries.is_empty()
        {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .p(px(16.))
                .child(icon_tile(IconName::CircleAlert, theme::danger(), 44.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("无法读取远端目录"),
                )
                .child(
                    div()
                        .max_w(px(300.))
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(theme::danger())
                        .child(error.clone()),
                )
                .child(
                    Button::new(file_pane_anchor(pane, "files-retry"))
                        .outline()
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.refresh_files_for_side(pane, cx);
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(theme::icon(IconName::RefreshCw, 12., theme::text_body()))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_medium()
                                        .text_color(theme::text_body())
                                        .child("重试"),
                                ),
                        ),
                )
                .into_any_element();
        }

        let status_text = if let Some(error) = &browser.error {
            error.clone()
        } else if let Some(status) = &browser.status {
            status.clone()
        } else if browser.loading {
            "正在刷新目录…".to_owned()
        } else if selected_count > 0 {
            format!("已选 {selected_count} 项 · Cmd/Ctrl 点击切换 · Shift 连选 · ↑↓/空格/Enter")
        } else if browser.protocol == MachineProtocol::Ssh {
            "Cmd/Ctrl 点击多选 · Shift 连选 · ↑↓/空格/Enter · 点击文本文件编辑".to_owned()
        } else {
            "Cmd/Ctrl 点击多选 · Shift 连选 · ↑↓/空格/Enter · 点击文件下载打开".to_owned()
        };
        let mono = cx.theme().mono_font_family.clone();
        let loading = browser.loading;
        let is_sftp = browser.protocol == MachineProtocol::Ssh;
        let can_upload = !loading && !batch_busy;
        let can_tools = !loading && is_sftp && !batch_busy;
        let can_folder_upload = can_upload && is_sftp;
        let can_new_folder = !loading && browser.file_action.is_none() && !batch_busy;
        let can_cleanup_downloads = browser.busy.is_none() && !batch_busy;
        let sort_label = browser.sort.label();
        let window_rows = pane_state.visible_range(browser.entries.len());
        let visible_entries = &browser.entries[window_rows.0..window_rows.1];
        let focus_handle = self.file_workspace.focus_handle.clone();

        v_flex()
            .size_full()
            .min_h(px(0.))
            .bg(theme::canvas())
            .overflow_hidden()
            .child(
                h_flex()
                    .h(px(40.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(2.))
                    .items_center()
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child(if pane == FilePaneSide::Right {
                                "文件 · 右栏"
                            } else {
                                "文件"
                            }),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "files-toggle-split"))
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip(if split_visible {
                                "折叠第二文件栏"
                            } else if can_toggle_split {
                                "开启双栏浏览"
                            } else {
                                "窗口较窄，已禁用第二栏"
                            })
                            .disabled(batch_busy || (!split_visible && !can_toggle_split))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_file_split(cx)))
                            .child(theme::icon(
                                IconName::Columns2,
                                15.,
                                if split_visible {
                                    theme::accent()
                                } else if can_toggle_split {
                                    theme::text_muted()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .when(!is_sftp, |this| {
                        this.child(
                            div()
                                .id(file_pane_anchor(pane, "files-protocol-badge"))
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(if browser.protocol == MachineProtocol::Ftp {
                                    theme::warning().opacity(0.14)
                                } else {
                                    theme::success().opacity(0.14)
                                })
                                .text_size(px(9.5))
                                .font_medium()
                                .text_color(if browser.protocol == MachineProtocol::Ftp {
                                    theme::warning()
                                } else {
                                    theme::success()
                                })
                                .child(match browser.protocol {
                                    MachineProtocol::Ftp => "FTP · 明文",
                                    MachineProtocol::Ftps => "FTPS · AUTH TLS",
                                    _ => "",
                                })
                                .test_support(),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new(file_pane_anchor(pane, "files-upload"))
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("上传本地文件")
                            .disabled(!can_upload)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.pick_upload_file(cx);
                                }
                            }))
                            .child(theme::icon(
                                IconName::Upload,
                                15.,
                                if can_upload {
                                    theme::text_muted()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "files-tools"))
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("文件工具：搜索、批量重命名、URL 下载与归档")
                            .disabled(!can_tools)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.open_file_tools(window, cx);
                                }
                            }))
                            .child(theme::icon(
                                IconName::Archive,
                                15.,
                                if can_tools {
                                    theme::text_muted()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "files-upload-folder"))
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("上传文件夹（递归）")
                            .disabled(!can_folder_upload)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.pick_upload_folder(cx);
                                }
                            }))
                            .child(theme::icon(
                                IconName::FolderUp,
                                15.,
                                if can_folder_upload {
                                    theme::text_muted()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "files-new-folder"))
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("新建文件夹")
                            .disabled(!can_new_folder)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.open_new_folder_input(window, cx);
                                }
                            }))
                            .child(theme::icon(
                                IconName::FolderPlus,
                                15.,
                                if can_new_folder {
                                    theme::text_muted()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "files-download-cleanup"))
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("按保留策略清理本机下载缓存与陈旧临时文件")
                            .disabled(!can_cleanup_downloads)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.cleanup_local_download_cache(cx);
                                }
                            }))
                            .child(theme::icon(
                                IconName::Eraser,
                                15.,
                                if can_cleanup_downloads {
                                    theme::text_muted()
                                } else {
                                    theme::text_faint()
                                },
                            )),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "files-refresh"))
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("刷新目录")
                            .disabled(loading || batch_busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.refresh_files_for_side(pane, cx);
                            }))
                            .child(theme::icon(
                                IconName::RefreshCw,
                                15.,
                                if loading {
                                    theme::text_faint()
                                } else {
                                    theme::text_muted()
                                },
                            )),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "files-sort"))
                            .ghost()
                            .size(px(28.))
                            .rounded(px(6.))
                            .tooltip("切换排序（目录优先）")
                            .disabled(batch_busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cycle_file_sort_for_side(pane, cx);
                            }))
                            .child(theme::icon(IconName::ArrowUpDown, 15., theme::text_muted())),
                    )
                    .child(
                        div()
                            .px(px(4.))
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(sort_label.to_owned()),
                    ),
            )
            .child(self.file_navigation_bar(browser, pane, cx))
            .when_some(browser.file_action.as_ref(), |this, action| {
                this.child(self.file_action_bar(action, browser.protocol, pane, cx))
            })
            .when_some(browser.clipboard.as_ref(), |this, clipboard| {
                this.child(self.file_clipboard_bar(clipboard, browser, pane, cx))
            })
            .child(self.file_batch_controls(browser, pane, cx))
            .child(
                h_flex()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child("名称"),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .text_right()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child("大小"),
                    )
                    .child(
                        div()
                            .w(px(88.))
                            .text_right()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child("修改时间"),
                    ),
            )
            .child(
                v_flex()
                    .id(file_pane_anchor(pane, "file-list"))
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .when_some(focus_handle, |this, focus_handle| {
                        this.track_focus(&focus_handle)
                    })
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        if this.handle_file_list_key(pane, event, window, cx) {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }))
                    .on_scroll(cx.listener(move |this, event: &ScrollEvent, _window, cx| {
                        this.handle_file_list_scroll(pane, event, cx);
                        cx.stop_propagation();
                    }))
                    .when(browser.entries.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .w_full()
                                .py(px(48.))
                                .items_center()
                                .gap(px(6.))
                                .child(theme::icon(IconName::FolderOpen, 20., theme::text_faint()))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(theme::text_muted())
                                        .child("这个目录是空的"),
                                ),
                        )
                    })
                    .when(window_rows.0 > 0, |this| {
                        this.child(
                            div()
                                .id(file_pane_anchor(pane, "file-list-window-before"))
                                .h(px(22.))
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(format!("↑ 上方还有 {} 项", window_rows.0))
                                .test_support(),
                        )
                    })
                    .children(visible_entries.iter().map(|entry| {
                        let selected = self
                            .file_workspace
                            .pane_state(pane)
                            .selection
                            .is_selected(&entry.path);
                        let focused = self
                            .file_workspace
                            .pane_state(pane)
                            .selection
                            .is_focused(&entry.path);
                        let context = FileRowContext {
                            busy: browser.busy.as_deref(),
                            mono: &mono,
                            protocol: browser.protocol,
                            pane,
                            selected,
                            focused,
                        };
                        self.file_row(entry, context, cx)
                    }))
                    .when(window_rows.1 < browser.entries.len(), |this| {
                        this.child(
                            div()
                                .id(file_pane_anchor(pane, "file-list-window-after"))
                                .h(px(22.))
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(format!(
                                    "↓ 下方还有 {} 项 · 滚轮或 End",
                                    browser.entries.len() - window_rows.1
                                ))
                                .test_support(),
                        )
                    })
                    .test_support(),
            )
            .when(!browser.uploads.is_empty(), |this| {
                this.child(self.upload_queue_panel(browser, pane, cx))
            })
            .child(
                h_flex()
                    .h(px(26.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(8.))
                    .items_center()
                    .border_t_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child(if window_rows.1 - window_rows.0 < browser.entries.len() {
                                format!(
                                    "{}–{} / {} 项",
                                    window_rows.0 + 1,
                                    window_rows.1,
                                    browser.entries.len()
                                )
                            } else {
                                format!("{} 项", browser.entries.len())
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_right()
                            .text_size(px(10.5))
                            .text_color(if browser.error.is_some() {
                                theme::danger()
                            } else {
                                theme::text_faint()
                            })
                            .child(status_text),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn file_batch_controls(
        &self,
        _browser: &FileBrowser,
        pane: FilePaneSide,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_state = self.file_workspace.pane_state(pane);
        let selected_count = pane_state.selection.selected_count();
        let is_active_pane = self.file_workspace.active_pane == pane;
        let split_visible = self.file_workspace.split_visible();
        let browser = self.file_browser_for_side(pane);
        let is_sftp = browser.is_some_and(|browser| browser.protocol == MachineProtocol::Ssh);
        let busy = self.file_workspace.batch_busy()
            || browser.is_some_and(|browser| {
                browser.loading
                    || browser.file_action.is_some()
                    || browser.active_upload.is_some()
                    || browser.busy.is_some()
            });
        let other_label = match pane.opposite() {
            FilePaneSide::Left => "左栏",
            FilePaneSide::Right => "右栏",
        };
        let has_selection = selected_count > 0;
        let batch_command = |id: String, label: &'static str, enabled: bool| {
            Button::new(id)
                .outline()
                .h(px(23.))
                .px(px(7.))
                .rounded(px(5.))
                .disabled(!enabled)
                .child(
                    div()
                        .text_size(px(9.5))
                        .font_medium()
                        .text_color(if enabled {
                            theme::text_body()
                        } else {
                            theme::text_faint()
                        })
                        .child(label),
                )
        };

        let mut bars = Vec::new();
        bars.push(
            h_flex()
                .id(file_pane_anchor(pane, "file-selection-bar"))
                .w_full()
                .min_h(px(32.))
                .flex_shrink_0()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .px(px(10.))
                .py(px(4.))
                .bg(theme::surface_raised())
                .border_b_1()
                .border_color(theme::hairline_soft())
                .child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .bg(if has_selection {
                            theme::accent().opacity(0.16)
                        } else {
                            theme::surface()
                        })
                        .text_size(px(9.5))
                        .font_medium()
                        .text_color(if has_selection {
                            theme::accent()
                        } else {
                            theme::text_faint()
                        })
                        .child(format!("已选 {selected_count}")),
                )
                .child(
                    batch_command(
                        file_pane_anchor(pane, "file-select-all"),
                        "全选",
                        browser.is_some_and(|browser| !browser.entries.is_empty()) && !busy,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_all_file_entries(pane, cx);
                    })),
                )
                .child(
                    batch_command(
                        file_pane_anchor(pane, "file-selection-clear"),
                        "清空",
                        has_selection && !self.file_workspace.batch_busy(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.clear_file_selection(pane, cx);
                    })),
                )
                .child(
                    batch_command(
                        file_pane_anchor(pane, "file-batch-download"),
                        "批量下载",
                        has_selection && !busy,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.start_batch_download_from_selection(pane, cx);
                    })),
                )
                .child(
                    batch_command(
                        file_pane_anchor(pane, "file-batch-copy"),
                        "复制所选",
                        has_selection && is_sftp && !busy,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_batch_clipboard_from_selection(pane, FileClipboardMode::Copy, cx);
                    })),
                )
                .child(
                    batch_command(
                        file_pane_anchor(pane, "file-batch-cut"),
                        "剪切所选",
                        has_selection && is_sftp && !busy,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_batch_clipboard_from_selection(pane, FileClipboardMode::Cut, cx);
                    })),
                )
                .when(split_visible, |this| {
                    this.child(
                        batch_command(
                            file_pane_anchor(pane, "file-batch-copy-other"),
                            if pane == FilePaneSide::Left {
                                "复制到右栏"
                            } else {
                                "复制到左栏"
                            },
                            has_selection && is_sftp && !busy,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_batch_transfer_to_other_pane(
                                pane,
                                FileClipboardMode::Copy,
                                cx,
                            );
                        })),
                    )
                    .child(
                        batch_command(
                            file_pane_anchor(pane, "file-batch-move-other"),
                            if pane == FilePaneSide::Left {
                                "移动到右栏"
                            } else {
                                "移动到左栏"
                            },
                            has_selection && is_sftp && !busy,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_batch_transfer_to_other_pane(
                                pane,
                                FileClipboardMode::Cut,
                                cx,
                            );
                        })),
                    )
                })
                .child(
                    batch_command(
                        file_pane_anchor(pane, "file-batch-delete"),
                        "批量删除",
                        has_selection && !busy,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_batch_delete_file_selection(pane, cx);
                    })),
                )
                .child(div().flex_1())
                .when(has_selection && split_visible, |this| {
                    this.child(
                        div()
                            .text_size(px(9.))
                            .text_color(theme::text_faint())
                            .child(format!("跨栏目标：{other_label}")),
                    )
                })
                .test_support()
                .into_any_element(),
        );

        if let Some(confirm) = self
            .file_workspace
            .batch_confirm
            .as_ref()
            .filter(|confirm| confirm.pane == pane)
        {
            bars.push(
                h_flex()
                    .id(file_pane_anchor(pane, "file-batch-delete-confirm-bar"))
                    .w_full()
                    .h(px(34.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .bg(theme::danger().opacity(0.1))
                    .border_b_1()
                    .border_color(theme::danger().opacity(0.35))
                    .child(theme::icon(IconName::TriangleAlert, 13., theme::danger()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(theme::text_body())
                            .child(format!(
                                "确认删除所选 {} 项？仅删除文件与空目录，非空目录会保留并汇总失败。",
                                confirm.entries.len()
                            )),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "file-batch-delete-confirm"))
                            .danger()
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(5.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_batch_delete_file_selection(cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_medium()
                                    .child("确认删除"),
                            ),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "file-batch-delete-cancel"))
                            .ghost()
                            .h(px(24.))
                            .px(px(7.))
                            .rounded(px(5.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_batch_delete_file_selection(cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_body())
                                    .child("取消"),
                            ),
                    )
                    .test_support()
                    .into_any_element(),
            );
        }

        if let Some(clipboard) = self.file_workspace.batch_clipboard.as_ref() {
            let action = match clipboard.mode {
                FileClipboardMode::Copy => "复制",
                FileClipboardMode::Cut => "剪切",
            };
            let blocked = self.file_workspace.batch_busy()
                || self.file_browser_for_side(pane).is_some_and(|browser| {
                    browser.node_id != clipboard.source_node_id
                        || browser.loading
                        || browser.protocol != MachineProtocol::Ssh
                });
            bars.push(
                h_flex()
                    .id(file_pane_anchor(pane, "file-batch-clipboard-bar"))
                    .w_full()
                    .h(px(34.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .bg(theme::surface())
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        div()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme::accent().opacity(0.14))
                            .text_size(px(9.))
                            .font_medium()
                            .text_color(theme::accent())
                            .child(format!("批量{action}")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(theme::text_body())
                            .child(format!(
                                "{} 项 · 来自 {}",
                                clipboard.entries.len(),
                                clipboard.source_directory
                            )),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "file-batch-paste"))
                            .outline()
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(5.))
                            .disabled(blocked)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.paste_file_batch_clipboard(cx);
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child("批量粘贴到当前目录"),
                            ),
                    )
                    .child(
                        Button::new(file_pane_anchor(pane, "file-batch-clipboard-clear"))
                            .ghost()
                            .h(px(24.))
                            .px(px(6.))
                            .rounded(px(5.))
                            .disabled(self.file_workspace.batch_busy())
                            .on_click(cx.listener(|this, _, _, cx| this.clear_batch_clipboard(cx)))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("清除"),
                            ),
                    )
                    .test_support()
                    .into_any_element(),
            );
        }

        if is_active_pane && let Some(run) = self.file_workspace.batch_run.as_ref() {
            let progress = run
                .progress
                .lock()
                .map(|progress| progress.clone())
                .unwrap_or_else(|_| FileBatchProgress::new(0));
            let detail = if progress.done {
                progress.summary(run.kind)
            } else {
                format!(
                    "{} {}/{} · {} · 失败 {}",
                    run.kind.label(),
                    progress.current_index.min(progress.total),
                    progress.total,
                    if progress.current_name.is_empty() {
                        "准备中".to_owned()
                    } else {
                        format!("正在{} {}", run.kind.verb(), progress.current_name)
                    },
                    progress.failed
                )
            };
            let ratio = if progress.total == 0 {
                0.0
            } else {
                ((progress.completed + progress.failed) as f32 / progress.total as f32)
                    .clamp(0.0, 1.0)
            };
            bars.push(
                v_flex()
                    .id(file_pane_anchor(pane, "file-batch-progress"))
                    .w_full()
                    .flex_shrink_0()
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(6.))
                    .bg(theme::surface_raised())
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::LoaderCircle, 12., theme::accent()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child(detail),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(3.))
                            .rounded(px(2.))
                            .bg(theme::surface_inset())
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(ratio))
                                    .rounded(px(2.))
                                    .bg(theme::accent()),
                            ),
                    )
                    .test_support()
                    .into_any_element(),
            );
        }

        v_flex()
            .w_full()
            .flex_shrink_0()
            .children(bars)
            .into_any_element()
    }

    pub(super) fn file_clipboard_bar(
        &self,
        clipboard: &FileClipboard,
        browser: &FileBrowser,
        pane: FilePaneSide,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (action, tone) = match clipboard.mode {
            FileClipboardMode::Copy => ("复制", theme::accent()),
            FileClipboardMode::Cut => ("剪切", theme::warning()),
        };
        let blocked = clipboard.busy
            || browser.loading
            || browser.file_action.is_some()
            || self.file_workspace.batch_busy();
        h_flex()
            .id(file_pane_anchor(pane, "file-clipboard-bar"))
            .h(px(34.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface_raised())
            .child(
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(tone.opacity(0.14))
                    .text_size(px(9.))
                    .font_medium()
                    .text_color(tone)
                    .child(action),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(10.5))
                    .text_color(theme::text_body())
                    .child(clipboard.source.name.clone()),
            )
            .child(
                Button::new(file_pane_anchor(pane, "file-paste"))
                    .outline()
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .disabled(blocked)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.activate_file_pane(pane, cx) {
                            this.paste_file_clipboard(cx);
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(if clipboard.busy {
                                "处理中…"
                            } else {
                                "粘贴到当前目录"
                            }),
                    ),
            )
            .child(
                Button::new(file_pane_anchor(pane, "file-clipboard-clear"))
                    .ghost()
                    .h(px(24.))
                    .px(px(6.))
                    .rounded(px(5.))
                    .disabled(blocked)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.activate_file_pane(pane, cx) {
                            this.clear_file_clipboard(cx);
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child("清除"),
                    ),
            )
            .into_any_element()
    }

    fn file_row(
        &self,
        entry: &SftpEntry,
        context: FileRowContext<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let FileRowContext {
            busy,
            mono,
            protocol,
            pane,
            selected,
            focused,
        } = context;
        let is_sftp = protocol == MachineProtocol::Ssh;
        let is_busy = busy.is_some_and(|name| name == entry.name);
        let icon = if entry.is_dir {
            IconName::Folder
        } else {
            file_icon(&entry.name)
        };
        let color = if entry.is_dir {
            theme::warning()
        } else {
            file_kind_color(&entry.name)
        };
        let group = file_pane_anchor(pane, &format!("file-row-{}", entry.name));
        div()
            .id(file_pane_anchor(
                pane,
                &format!("file-entry-{}", entry.name),
            ))
            .group(group.clone())
            .relative()
            .w_full()
            .h(px(32.))
            .flex_shrink_0()
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_pointer()
            .when(selected, |this| this.bg(theme::accent().opacity(0.11)))
            .when(focused, |this| {
                this.bg(if selected {
                    theme::accent().opacity(0.16)
                } else {
                    theme::surface_raised()
                })
            })
            .hover(|style| style.bg(theme::surface_raised()))
            .on_click(cx.listener({
                let entry = entry.clone();
                move |this, event: &ClickEvent, window, cx| {
                    this.handle_file_entry_click(pane, entry.clone(), event, window, cx);
                }
            }))
            .child(
                div()
                    .size(px(14.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(if selected {
                        theme::accent()
                    } else {
                        theme::hairline_soft()
                    })
                    .bg(if selected {
                        theme::accent()
                    } else {
                        theme::surface_inset()
                    })
                    .when(selected, |this| {
                        this.child(theme::icon(IconName::Check, 9., theme::primary_ink()))
                    }),
            )
            .child(theme::icon(icon, 16., color))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.5))
                    .text_color(if entry.is_dir {
                        theme::text_body()
                    } else {
                        theme::text_strong()
                    })
                    .child(entry.name.clone()),
            )
            .when(entry.is_symlink, |this| {
                this.child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme::surface_raised())
                        .text_size(px(9.5))
                        .text_color(theme::text_faint())
                        .child("link"),
                )
            })
            .when(is_busy, |this| {
                this.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_muted())
                        .child("下载中…"),
                )
            })
            .child(
                div()
                    .w(px(60.))
                    .flex_shrink_0()
                    .text_right()
                    .font_family(mono.clone())
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child(if entry.is_dir {
                        "—".to_owned()
                    } else {
                        format_size(entry.size)
                    }),
            )
            .child(
                div()
                    .w(px(88.))
                    .flex_shrink_0()
                    .text_right()
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child(format_time_ms(entry.modified_ms)),
            )
            .child(
                h_flex()
                    .absolute()
                    .right(px(6.))
                    .top(px(4.))
                    .h(px(24.))
                    .items_center()
                    .gap(px(1.))
                    .px(px(3.))
                    .rounded(px(6.))
                    .bg(theme::surface_raised())
                    .opacity(0.)
                    .group_hover(group, |style| style.opacity(1.))
                    .when(entry.is_dir && is_sftp, |this| {
                        this.child(
                            Button::new(file_pane_anchor(
                                pane,
                                &format!("file-download-dir-{}", entry.name),
                            ))
                            .ghost()
                            .h(px(22.))
                            .px(px(5.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, _, cx| {
                                    if this.activate_file_pane(pane, cx) {
                                        this.pick_download_directory(entry.clone(), cx);
                                    }
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child("下载"),
                            ),
                        )
                    })
                    .when(!entry.is_dir && !is_sftp, |this| {
                        this.child(
                            Button::new(file_pane_anchor(
                                pane,
                                &format!("file-download-{}", entry.name),
                            ))
                            .ghost()
                            .h(px(22.))
                            .px(px(5.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, _, cx| {
                                    if this.activate_file_pane(pane, cx) {
                                        this.download_and_open_file(entry.path.clone(), cx);
                                    }
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child("下载打开"),
                            ),
                        )
                    })
                    .when(is_sftp, |this| {
                        this.child(
                            Button::new(file_pane_anchor(
                                pane,
                                &format!("file-copy-{}", entry.name),
                            ))
                            .ghost()
                            .h(px(22.))
                            .px(px(5.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, _, cx| {
                                    if this.activate_file_pane(pane, cx) {
                                        this.copy_file_entry(entry.clone(), cx);
                                    }
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child("复制"),
                            ),
                        )
                        .child(
                            Button::new(file_pane_anchor(
                                pane,
                                &format!("file-cut-{}", entry.name),
                            ))
                            .ghost()
                            .h(px(22.))
                            .px(px(5.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, _, cx| {
                                    if this.activate_file_pane(pane, cx) {
                                        this.cut_file_entry(entry.clone(), cx);
                                    }
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child("剪切"),
                            ),
                        )
                        .child(
                            Button::new(file_pane_anchor(
                                pane,
                                &format!("file-permissions-{}", entry.name),
                            ))
                            .ghost()
                            .h(px(22.))
                            .px(px(5.))
                            .rounded(px(4.))
                            .on_click(cx.listener({
                                let entry = entry.clone();
                                move |this, _, window, cx| {
                                    if this.activate_file_pane(pane, cx) {
                                        this.begin_permissions_entry(entry.clone(), window, cx);
                                    }
                                    cx.stop_propagation();
                                }
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child("权限"),
                            ),
                        )
                    })
                    .child(
                        Button::new(file_pane_anchor(
                            pane,
                            &format!("file-rename-{}", entry.name),
                        ))
                        .ghost()
                        .size(px(22.))
                        .rounded(px(4.))
                        .on_click(cx.listener({
                            let entry = entry.clone();
                            move |this, _, window, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.begin_rename_entry(entry.clone(), window, cx);
                                }
                                cx.stop_propagation();
                            }
                        }))
                        .child(theme::icon(
                            IconName::Pencil,
                            12.,
                            theme::text_muted(),
                        )),
                    )
                    .child(
                        Button::new(file_pane_anchor(
                            pane,
                            &format!("file-delete-{}", entry.name),
                        ))
                        .ghost()
                        .size(px(22.))
                        .rounded(px(4.))
                        .on_click(cx.listener({
                            let entry = entry.clone();
                            move |this, _, _, cx| {
                                if this.activate_file_pane(pane, cx) {
                                    this.request_delete_entry(entry.clone(), cx);
                                }
                                cx.stop_propagation();
                            }
                        }))
                        .child(theme::icon(
                            IconName::Trash,
                            12.,
                            theme::text_muted(),
                        )),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

fn same_remote_directory(left: &str, right: &str) -> bool {
    let left = left.trim_end_matches('/');
    let right = right.trim_end_matches('/');
    left.is_empty() == right.is_empty() && left == right
}

fn remote_target_inside_source(source_path: &str, target_directory: &str) -> bool {
    let source = source_path.trim_end_matches('/');
    let target = target_directory.trim_end_matches('/');
    target == source
        || target
            .strip_prefix(source)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn plan_file_batch_transfer(
    mode: FileBatchTransferMode,
    entries: &[SftpEntry],
    source_directory: &str,
    target_directory: &str,
    target_entries: &[SftpEntry],
) -> Vec<FileBatchTransferPlan> {
    let mut reserved = Vec::new();
    entries
        .iter()
        .map(|entry| {
            let mut error = None;
            let mut target_path = None;
            if entry.is_symlink {
                error = Some("符号链接不允许复制或移动".to_owned());
            } else if mode == FileBatchTransferMode::Move
                && same_remote_directory(source_directory, target_directory)
            {
                error = Some("源目录与目标目录相同".to_owned());
            } else if entry.is_dir && remote_target_inside_source(&entry.path, target_directory) {
                error = Some("不能复制或移动到自身或子目录".to_owned());
            } else {
                let target_name = match mode {
                    FileBatchTransferMode::Copy => {
                        unique_remote_name(target_entries, &reserved, &entry.name)
                    }
                    FileBatchTransferMode::Move => {
                        if target_entries
                            .iter()
                            .any(|target| target.name == entry.name)
                            || reserved.iter().any(|name| name == &entry.name)
                        {
                            error = Some("目标目录已存在同名项目".to_owned());
                            entry.name.clone()
                        } else {
                            entry.name.clone()
                        }
                    }
                };
                if error.is_none() {
                    reserved.push(target_name.clone());
                    target_path = Some(join_remote_path(target_directory, &target_name));
                }
            }
            FileBatchTransferPlan {
                name: entry.name.clone(),
                source_path: entry.path.clone(),
                target_path,
                error,
            }
        })
        .collect()
}

fn execute_file_batch_work(
    runtime: &NativeRuntime,
    work: FileBatchWork,
    progress: &Arc<Mutex<FileBatchProgress>>,
) {
    let total = work.total();
    if let Ok(mut state) = progress.lock() {
        state.total = total;
    }
    let record_success = |progress: &Arc<Mutex<FileBatchProgress>>| {
        if let Ok(mut state) = progress.lock() {
            state.completed += 1;
        }
    };
    let record_failure = |progress: &Arc<Mutex<FileBatchProgress>>, name: &str, message: String| {
        if let Ok(mut state) = progress.lock() {
            state.failed += 1;
            state.errors.push(format!("{name}: {message}"));
        }
    };
    let set_current = |progress: &Arc<Mutex<FileBatchProgress>>, index: usize, name: &str| {
        if let Ok(mut state) = progress.lock() {
            state.current_index = index + 1;
            state.current_name = name.to_owned();
        }
    };

    match work {
        FileBatchWork::Transfer {
            node_id,
            mode,
            plans,
        } => {
            for (index, plan) in plans.iter().enumerate() {
                set_current(progress, index, &plan.name);
                if let Some(error) = &plan.error {
                    record_failure(progress, &plan.name, error.clone());
                    continue;
                }
                let Some(target_path) = &plan.target_path else {
                    record_failure(progress, &plan.name, "缺少目标路径".to_owned());
                    continue;
                };
                let result = match mode {
                    FileBatchTransferMode::Copy => {
                        runtime.copy_sftp_entry_blocking(&node_id, &plan.source_path, target_path)
                    }
                    FileBatchTransferMode::Move => {
                        runtime.rename_sftp_entry_blocking(&node_id, &plan.source_path, target_path)
                    }
                };
                match result {
                    Ok(_) => record_success(progress),
                    Err(error) => record_failure(
                        progress,
                        &plan.name,
                        format!("{} ({})", error, error.code()),
                    ),
                }
            }
        }
        FileBatchWork::Delete {
            node_id,
            protocol,
            entries,
        } => {
            for (index, entry) in entries.iter().enumerate() {
                set_current(progress, index, &entry.name);
                let result = match protocol {
                    MachineProtocol::Ssh => {
                        runtime.delete_sftp_entry_blocking(&node_id, &entry.path)
                    }
                    MachineProtocol::Ftp | MachineProtocol::Ftps => runtime
                        .remove_ftp_entry_blocking(&node_id, &entry.path, false)
                        .map(|_| ()),
                    MachineProtocol::Telnet => Err(RuntimeError::InvalidArgument(
                        "Telnet 不支持文件删除".to_owned(),
                    )),
                };
                match result {
                    Ok(()) => record_success(progress),
                    Err(error) => record_failure(
                        progress,
                        &entry.name,
                        format!("{} ({})", error, error.code()),
                    ),
                }
            }
        }
        FileBatchWork::Download {
            node_id,
            protocol,
            entries,
            local_parent,
        } => {
            for (index, entry) in entries.iter().enumerate() {
                set_current(progress, index, &entry.name);
                let result = if entry.is_dir {
                    match (protocol, local_parent.as_ref()) {
                        (MachineProtocol::Ssh, Some(parent)) => runtime
                            .download_sftp_directory_blocking(&node_id, &entry.path, parent)
                            .map(|_| ()),
                        (MachineProtocol::Ssh, None) => Err(RuntimeError::InvalidArgument(
                            "缺少批量目录下载的本地目标".to_owned(),
                        )),
                        (MachineProtocol::Ftp | MachineProtocol::Ftps, _) => Err(
                            RuntimeError::InvalidArgument("FTP/FTPS 不支持递归目录下载".to_owned()),
                        ),
                        (MachineProtocol::Telnet, _) => Err(RuntimeError::InvalidArgument(
                            "Telnet 不支持文件下载".to_owned(),
                        )),
                    }
                } else {
                    match protocol {
                        MachineProtocol::Ssh => runtime
                            .download_sftp_file_blocking(&node_id, &entry.path)
                            .map(|_| ()),
                        MachineProtocol::Ftp | MachineProtocol::Ftps => runtime
                            .download_ftp_file_blocking(&node_id, &entry.path)
                            .map(|_| ()),
                        MachineProtocol::Telnet => Err(RuntimeError::InvalidArgument(
                            "Telnet 不支持文件下载".to_owned(),
                        )),
                    }
                };
                match result {
                    Ok(()) => record_success(progress),
                    Err(error) => record_failure(
                        progress,
                        &entry.name,
                        format!("{} ({})", error, error.code()),
                    ),
                }
            }
        }
    }
    if let Ok(mut state) = progress.lock() {
        state.done = true;
    }
}

pub(super) fn files_preview_panel(protocol: MachineProtocol) -> AnyElement {
    const PREVIEW: [(&str, bool, u64, &str); 5] = [
        ("logs", true, 0, "—"),
        ("deploy", true, 0, "—"),
        ("compose.yaml", false, 1_204, "11-28 09:14"),
        ("README.md", false, 3_418, "11-27 17:42"),
        ("release.tar.gz", false, 48_211_456, "11-29 22:05"),
    ];
    let rows = PREVIEW.iter().map(|(name, is_dir, size, modified)| {
        h_flex()
            .h(px(32.))
            .w_full()
            .px(px(12.))
            .gap(px(9.))
            .items_center()
            .child(theme::icon(
                if *is_dir {
                    IconName::Folder
                } else {
                    file_icon(name)
                },
                16.,
                if *is_dir {
                    theme::warning()
                } else {
                    file_kind_color(name)
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.5))
                    .text_color(if *is_dir {
                        theme::text_body()
                    } else {
                        theme::text_strong()
                    })
                    .child(*name),
            )
            .child(
                div()
                    .w(px(60.))
                    .text_right()
                    .font_family("monospace")
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child(if *is_dir {
                        "—".to_owned()
                    } else {
                        format_size(*size)
                    }),
            )
            .child(
                div()
                    .w(px(88.))
                    .text_right()
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child(*modified),
            )
    });
    v_flex()
        .size_full()
        .min_h(px(0.))
        .bg(theme::canvas())
        .overflow_hidden()
        .child(
            h_flex()
                .h(px(40.))
                .flex_shrink_0()
                .px(px(12.))
                .items_center()
                .gap(px(8.))
                .border_b_1()
                .border_color(theme::hairline_soft())
                .child(
                    div()
                        .text_size(px(14.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child("文件"),
                )
                .child(
                    div()
                        .id("files-preview-protocol")
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme::accent().opacity(0.14))
                        .text_size(px(9.5))
                        .font_medium()
                        .text_color(theme::accent())
                        .child(protocol.label())
                        .test_support(),
                )
                .child(div().flex_1())
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.))
                        .opacity(0.45)
                        .child(theme::icon(IconName::Upload, 15., theme::text_faint()))
                        .child(theme::icon(IconName::FolderUp, 15., theme::text_faint()))
                        .child(theme::icon(IconName::FolderPlus, 15., theme::text_faint()))
                        .child(theme::icon(IconName::RefreshCw, 15., theme::text_faint()))
                        .child(theme::icon(IconName::ArrowUpDown, 15., theme::text_faint())),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_faint())
                        .child("预览"),
                ),
        )
        .child(
            h_flex()
                .h(px(36.))
                .flex_shrink_0()
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .border_b_1()
                .border_color(theme::hairline_soft())
                .child(theme::icon(IconName::ArrowUp, 14., theme::text_faint()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.5))
                        .text_color(theme::text_body())
                        .child("/srv/app"),
                )
                .child(theme::icon(IconName::Star, 14., theme::text_faint())),
        )
        .child(
            h_flex()
                .h(px(26.))
                .flex_shrink_0()
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child("名称"),
                )
                .child(
                    div()
                        .w(px(60.))
                        .text_right()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child("大小"),
                )
                .child(
                    div()
                        .w(px(88.))
                        .text_right()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child("修改时间"),
                ),
        )
        .child(v_flex().id("file-list").children(rows).test_support())
        .child(div().flex_1())
        .child(
            h_flex()
                .h(px(26.))
                .flex_shrink_0()
                .px(px(12.))
                .items_center()
                .border_t_1()
                .border_color(theme::hairline_soft())
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child("5 项 · 预览"),
                ),
        )
        .into_any_element()
}

pub(super) fn join_remote_path(directory: &str, name: &str) -> String {
    let directory = directory.trim_end_matches('/');
    if directory.is_empty() {
        format!("/{name}")
    } else {
        format!("{directory}/{name}")
    }
}

pub(super) fn ftp_entry_to_ui(directory: &str, entry: FtpEntry) -> SftpEntry {
    SftpEntry {
        path: join_remote_path(directory, &entry.name),
        name: entry.name,
        is_dir: matches!(entry.kind, FtpEntryKind::Directory),
        is_symlink: matches!(entry.kind, FtpEntryKind::Link),
        size: entry.size.unwrap_or(0),
        modified_ms: entry.modified.as_deref().and_then(parse_ftp_modified_ms),
        permissions: None,
    }
}

fn parse_ftp_modified_ms(raw: &str) -> Option<i64> {
    let digits: String = raw.chars().filter(char::is_ascii_digit).take(14).collect();
    if digits.len() != 14 || raw.chars().any(char::is_control) {
        return None;
    }
    let year = digits[0..4].parse::<i64>().ok()?;
    let month = digits[4..6].parse::<i64>().ok()?;
    let day = digits[6..8].parse::<i64>().ok()?;
    let hour = digits[8..10].parse::<i64>().ok()?;
    let minute = digits[10..12].parse::<i64>().ok()?;
    let second = digits[12..14].parse::<i64>().ok()?;
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=9999).contains(&year)
        || !(1..=max_day).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let adjusted_year = year - i64::from(month <= 2);
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year - 399
    } / 400;
    let year_of_era = adjusted_year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days_since_epoch = era * 146_097 + day_of_era - 719_468;
    Some((days_since_epoch * 86_400 + hour * 3_600 + minute * 60 + second).saturating_mul(1_000))
}

pub(super) fn unique_remote_name(
    entries: &[SftpEntry],
    reserved: &[String],
    desired: &str,
) -> String {
    let taken = |name: &str| {
        entries.iter().any(|entry| entry.name == name)
            || reserved.iter().any(|reserved| reserved == name)
    };
    if !taken(desired) {
        return desired.to_owned();
    }
    let (stem, extension) = match desired.rfind('.') {
        Some(index) if index > 0 => (&desired[..index], &desired[index..]),
        _ => (desired, ""),
    };
    for index in 1..10_000 {
        let candidate = format!("{stem} ({index}){extension}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    format!("{stem}-upload{extension}")
}

pub(super) fn sort_file_entries(entries: &mut [SftpEntry], sort: FileSort) {
    entries.sort_by(|left, right| {
        right.is_dir.cmp(&left.is_dir).then_with(|| match sort {
            FileSort::Name => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
            FileSort::Size => right
                .size
                .cmp(&left.size)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase())),
            FileSort::Modified => right
                .modified_ms
                .cmp(&left.modified_ms)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase())),
        })
    });
}

pub(super) fn remember_recent_directory(list: &mut Vec<String>, path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let before = list.clone();
    list.retain(|existing| existing != path);
    list.insert(0, path.to_owned());
    list.truncate(16);
    before != *list
}

pub(super) fn validate_entry_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\0')
    {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(super) fn parse_permission_mode(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    if !(3..=4).contains(&trimmed.len())
        || !trimmed
            .chars()
            .all(|character| matches!(character, '0'..='7'))
    {
        return None;
    }
    u32::from_str_radix(trimmed, 8)
        .ok()
        .filter(|mode| *mode <= 0o7777)
}

pub(super) fn upload_queue_counts(browser: &FileBrowser) -> (usize, usize) {
    let completed = browser
        .uploads
        .iter()
        .filter(|task| matches!(task.status, UploadTaskStatus::Done { .. }))
        .count();
    let failed = browser
        .uploads
        .iter()
        .filter(|task| matches!(task.status, UploadTaskStatus::Failed(_)))
        .count();
    (completed, failed)
}

pub(super) fn upload_status_label(
    local_name: &str,
    sent: u64,
    total: Option<u64>,
    percent: Option<f32>,
) -> String {
    match (total, percent) {
        (Some(total), Some(percent)) if total > 0 => format!(
            "正在上传 {local_name} · {} / {} · {percent:.0}%",
            format_size(sent),
            format_size(total)
        ),
        (Some(total), _) => format!("正在上传 {local_name} · {}", format_size(total)),
        _ => format!("正在上传 {local_name} · {}", format_size(sent)),
    }
}

pub(super) fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub(super) fn format_time_ms(ms: Option<i64>) -> String {
    let Some(ms) = ms else {
        return "—".to_owned();
    };
    let seconds = ms.div_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let remaining = seconds.rem_euclid(86_400);
    let hour = remaining / 3600;
    let minute = (remaining % 3600) / 60;
    let (_, month, day) = civil_from_days(days);
    format!("{month:02}-{day:02} {hour:02}:{minute:02}")
}

pub(super) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = year + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

pub(super) fn is_editable_text_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    if matches!(
        lower.as_str(),
        "dockerfile"
            | "makefile"
            | "readme"
            | "license"
            | "changelog"
            | ".env"
            | ".gitignore"
            | ".editorconfig"
            | "authorized_keys"
            | "known_hosts"
            | "config"
            | "hosts"
            | "crontab"
    ) || lower.starts_with(".env.")
    {
        return true;
    }
    let extension = lower.rsplit('.').next().unwrap_or_default();
    matches!(
        extension,
        "txt"
            | "md"
            | "markdown"
            | "json"
            | "jsonc"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "config"
            | "env"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "rs"
            | "py"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "go"
            | "java"
            | "kt"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "cs"
            | "rb"
            | "php"
            | "lua"
            | "sql"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "xml"
            | "log"
            | "service"
            | "socket"
            | "timer"
            | "properties"
            | "csv"
            | "tsv"
            | "gitignore"
            | "dockerignore"
            | "editorconfig"
    )
}

pub(super) fn language_for_path(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let extension = name.rsplit('.').next().unwrap_or_default();
    match name.as_str() {
        "dockerfile" => return "dockerfile",
        "makefile" | "gnumakefile" => return "make",
        _ => {}
    }
    match extension {
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "mts" | "cts" | "tsx" => "typescript",
        "json" | "jsonc" => "json",
        "sh" | "bash" | "zsh" | "fish" => "bash",
        "py" => "python",
        "rs" => "rust",
        "go" => "go",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" => "cpp",
        "cs" => "csharp",
        "rb" => "ruby",
        "php" => "php",
        "lua" => "lua",
        "css" | "scss" => "css",
        "html" | "htm" => "html",
        "xml" | "svg" => "xml",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "md" | "markdown" => "markdown",
        "ini" | "cfg" | "conf" | "properties" => "ini",
        "sql" => "sql",
        "diff" | "patch" => "diff",
        _ => "plaintext",
    }
}

fn detect_indentation(content: &str) -> gpui_kit::base::input::TabSize {
    let mut tab_lines = 0usize;
    let mut space_lines = 0usize;
    let mut space_indent = 0usize;
    for line in content.lines().take(2_000) {
        if line.starts_with('\t') {
            tab_lines += 1;
            continue;
        }
        let spaces = line
            .chars()
            .take_while(|character| *character == ' ')
            .count();
        if spaces > 0 {
            space_lines += 1;
            space_indent = if space_indent == 0 {
                spaces
            } else {
                greatest_common_divisor(space_indent, spaces)
            };
        }
    }
    if tab_lines > space_lines {
        return gpui_kit::base::input::TabSize {
            tab_size: 4,
            hard_tabs: true,
        };
    }
    let tab_size = if (2..=8).contains(&space_indent) {
        space_indent
    } else {
        4
    };
    gpui_kit::base::input::TabSize {
        tab_size,
        hard_tabs: false,
    }
}

fn greatest_common_divisor(left: usize, right: usize) -> usize {
    let (mut left, mut right) = (left, right);
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

pub(super) fn file_icon(name: &str) -> IconName {
    let extension = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    match extension.as_str() {
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" => IconName::FileArchive,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" => IconName::FileImage,
        "rs" | "go" | "py" | "js" | "ts" | "json" | "toml" | "yaml" | "yml" | "sh" | "md"
        | "conf" | "sql" | "html" | "css" => IconName::FileCode,
        _ => IconName::FileText,
    }
}

pub(super) fn file_kind_color(name: &str) -> Hsla {
    let extension = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    match extension.as_str() {
        "yaml" | "yml" | "toml" | "json" | "conf" | "ini" | "cfg" | "properties" => theme::blue(),
        "sh" | "bash" | "zsh" | "py" | "js" | "ts" | "go" | "rs" | "sql" => theme::success(),
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" => theme::warning(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" => theme::violet(),
        "md" | "txt" | "log" | "csv" | "tsv" => theme::text_muted(),
        _ => theme::text_faint(),
    }
}

fn files_icon_button(
    id: impl Into<gpui::ElementId>,
    icon: IconName,
    enabled: bool,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .child(theme::icon(
            icon,
            15.,
            if enabled {
                theme::text_muted()
            } else {
                theme::text_faint().opacity(0.5)
            },
        ));
    if enabled {
        base.cursor_pointer()
            .hover(|style| style.bg(theme::surface_raised()))
    } else {
        base
    }
}

fn files_pane_header(node: Option<&NodeSummary>, mode: &'static str) -> AnyElement {
    h_flex()
        .h(px(40.))
        .flex_shrink_0()
        .px(px(16.))
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme::hairline_soft())
        .child(theme::icon(IconName::FileText, 15., theme::text_muted()))
        .child(
            div()
                .text_size(px(13.))
                .font_semibold()
                .text_color(theme::text_body())
                .child("编辑器"),
        )
        .when_some(node, |this, node| {
            this.child(
                div()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.5))
                    .text_color(theme::text_faint())
                    .child(node.name.clone()),
            )
        })
        .child(div().flex_1())
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::text_faint())
                .child(mode),
        )
        .into_any_element()
}

fn format_editor_conflict_error(error: &RuntimeError) -> String {
    let detail = error.to_string();
    let lower = detail.to_ascii_lowercase();
    let missing = lower.contains("no such file")
        || lower.contains("not found")
        || detail.contains("已被删除");
    if missing {
        format!(
            "远端文件已删除或移动 ({}): {detail}。本地编辑已保留，可重试载入远端或另存为。",
            error.code()
        )
    } else {
        format!(
            "无法读取远端最新内容 ({}): {detail}。本地编辑已保留，可重试载入远端或另存为。",
            error.code()
        )
    }
}

const EDITOR_DIFF_UI_ROWS: usize = 500;
const EDITOR_MERGE_DIFF_UI_ROWS: usize = 80;
const EDITOR_MERGE_PREVIEW_LINES: usize = 100;

fn editor_diff_stats(result: &DiffResult) -> String {
    format!(
        "+{} -{} · 修改 {}",
        result.additions, result.deletions, result.modifications
    )
}

fn editor_diff_rows(result: &DiffResult, id_prefix: &str, row_limit: usize) -> AnyElement {
    let changed = result
        .lines
        .iter()
        .filter(|line| line.kind != DiffKind::Equal)
        .collect::<Vec<_>>();
    let total = changed.len();
    let mut rows = Vec::with_capacity(changed.len().min(row_limit) + 1);
    for (index, line) in changed.into_iter().take(row_limit).enumerate() {
        let row = match line.kind {
            DiffKind::Modified => {
                let old_line = line.old_line.unwrap_or_default();
                let new_line = line.new_line.unwrap_or_default();
                let replacement = line.replacement.as_deref().unwrap_or_default();
                div()
                    .id(format!("{id_prefix}-{index}"))
                    .w_full()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .bg(theme::warning().opacity(0.06))
                    .font_family("monospace")
                    .text_size(px(10.))
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_color(theme::danger())
                            .child(format!("- {old_line:>4}  {}", line.text)),
                    )
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_color(theme::success())
                            .child(format!("+ {new_line:>4}  {replacement}")),
                    )
                    .test_support()
            }
            DiffKind::Added => {
                let new_line = line.new_line.unwrap_or_default();
                div()
                    .id(format!("{id_prefix}-{index}"))
                    .w_full()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .bg(theme::success().opacity(0.07))
                    .font_family("monospace")
                    .text_size(px(10.))
                    .whitespace_nowrap()
                    .text_color(theme::success())
                    .child(format!("+ {new_line:>4}  {}", line.text))
                    .test_support()
            }
            DiffKind::Deleted => {
                let old_line = line.old_line.unwrap_or_default();
                div()
                    .id(format!("{id_prefix}-{index}"))
                    .w_full()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .bg(theme::danger().opacity(0.07))
                    .font_family("monospace")
                    .text_size(px(10.))
                    .whitespace_nowrap()
                    .text_color(theme::danger())
                    .child(format!("- {old_line:>4}  {}", line.text))
                    .test_support()
            }
            DiffKind::Equal => {
                let line_number = line.new_line.unwrap_or_default();
                div()
                    .id(format!("{id_prefix}-{index}"))
                    .w_full()
                    .px(px(8.))
                    .py(px(4.))
                    .font_family("monospace")
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child(format!("  {line_number:>4}  {}", line.text))
                    .test_support()
            }
        };
        rows.push(row.into_any_element());
    }
    if total > row_limit {
        rows.push(
            div()
                .id(format!("{id_prefix}-truncated"))
                .px(px(8.))
                .py(px(4.))
                .text_size(px(10.))
                .text_color(theme::text_faint())
                .child(format!("仅显示前 {row_limit} 条差异，共 {total} 条"))
                .test_support()
                .into_any_element(),
        );
    }
    v_flex()
        .w_full()
        .gap(px(2.))
        .children(rows)
        .into_any_element()
}

fn editor_merge_diff_section(title: &str, result: &DiffResult, id_prefix: &str) -> AnyElement {
    let too_large = result.limited.as_ref().is_some_and(DiffLimit::is_too_large);
    v_flex()
        .w_full()
        .gap(px(4.))
        .p(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::hairline_soft())
        .bg(theme::surface_inset())
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(10.))
                        .font_medium()
                        .text_color(theme::text_body())
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme::text_muted())
                        .child(editor_diff_stats(result)),
                ),
        )
        .when_some(result.limited.as_ref(), |this, limit| {
            this.child(
                div()
                    .id(format!("{id_prefix}-notice"))
                    .text_size(px(10.))
                    .text_color(theme::warning())
                    .child(limit.message())
                    .test_support(),
            )
        })
        .when(!too_large && !result.has_changes(), |this| {
            this.child(
                div()
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child("相对冲突前没有差异"),
            )
        })
        .when(!too_large && result.has_changes(), |this| {
            this.child(editor_diff_rows(
                result,
                id_prefix,
                EDITOR_MERGE_DIFF_UI_ROWS,
            ))
        })
        .into_any_element()
}

#[cfg(test)]
mod indentation_tests {
    use super::detect_indentation;

    #[test]
    fn detects_spaces_tabs_and_defaults() {
        let four = detect_indentation(
            "fn main() {\n    let value = 1;\n    if value > 0 {\n        value\n    }\n}\n",
        );
        assert_eq!(four.tab_size, 4);
        assert!(!four.hard_tabs);

        let two = detect_indentation("root:\n  child:\n    nested: true\n");
        assert_eq!(two.tab_size, 2);
        assert!(!two.hard_tabs);

        let tabs = detect_indentation(
            "fn main() {\n\tlet value = 1;\n\tif value > 0 {\n\t\tvalue\n\t}\n}\n",
        );
        assert_eq!(tabs.tab_size, 4);
        assert!(tabs.hard_tabs);

        let plain = detect_indentation("no indentation\n");
        assert_eq!(plain.tab_size, 4);
        assert!(!plain.hard_tabs);
    }
}

#[cfg(test)]
mod file_workspace_tests {
    use gpui_kit::Modifiers;
    use orbit_runtime::SftpEntry;

    use super::{
        FILE_LIST_WINDOW_ROWS, FileBatchKind, FileBatchProgress, FileBatchTransferMode,
        FileKeyAction, FilePaneViewState, FileSelectionState, plan_file_batch_transfer,
        remote_target_inside_source, same_remote_directory,
    };

    fn entry(name: &str, is_dir: bool, is_symlink: bool) -> SftpEntry {
        SftpEntry {
            name: name.to_owned(),
            path: format!("/srv/{name}"),
            is_dir,
            is_symlink,
            size: if is_dir { 0 } else { 10 },
            modified_ms: Some(1),
            permissions: None,
        }
    }

    fn entries(count: usize) -> Vec<SftpEntry> {
        (0..count)
            .map(|index| entry(&format!("item-{index:04}.txt"), false, false))
            .collect()
    }

    #[test]
    fn selection_click_and_keyboard_support_toggle_range_all_and_refresh_pruning() {
        let files = vec![
            entry("alpha.txt", false, false),
            entry("beta.txt", false, false),
            entry("gamma.txt", false, false),
            entry("delta.txt", false, false),
        ];
        let modifiers = Modifiers::default();
        let command = Modifiers {
            platform: true,
            ..Modifiers::default()
        };
        let control = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        let range = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let mut selection = FileSelectionState::default();

        assert!(!selection.handle_click(
            &files,
            "/srv/alpha.txt",
            modifiers,
            FILE_LIST_WINDOW_ROWS
        ));
        assert!(selection.selected_count() == 0);
        assert!(selection.handle_click(&files, "/srv/alpha.txt", command, FILE_LIST_WINDOW_ROWS));
        assert!(selection.is_selected("/srv/alpha.txt"));
        assert!(selection.is_focused("/srv/alpha.txt"));
        assert!(selection.handle_click(&files, "/srv/beta.txt", control, FILE_LIST_WINDOW_ROWS));
        assert_eq!(selection.selected_count(), 2);
        assert!(selection.handle_click(&files, "/srv/beta.txt", control, FILE_LIST_WINDOW_ROWS));
        assert_eq!(selection.selected_count(), 1);
        assert!(!selection.is_selected("/srv/beta.txt"));

        selection.anchor_path = Some("/srv/alpha.txt".to_owned());
        assert!(selection.handle_click(&files, "/srv/gamma.txt", range, FILE_LIST_WINDOW_ROWS));
        assert!(selection.is_selected("/srv/alpha.txt"));
        assert!(selection.is_selected("/srv/beta.txt"));
        assert!(selection.is_selected("/srv/gamma.txt"));
        assert!(!selection.is_selected("/srv/delta.txt"));

        let all = Modifiers {
            platform: true,
            ..Modifiers::default()
        };
        assert_eq!(
            selection.handle_key(&files, "a", all, FILE_LIST_WINDOW_ROWS),
            FileKeyAction::SelectionChanged
        );
        assert_eq!(selection.selected_count(), files.len());
        assert_eq!(
            selection.handle_key(&files, "home", modifiers, FILE_LIST_WINDOW_ROWS),
            FileKeyAction::SelectionChanged
        );
        assert!(selection.is_focused("/srv/alpha.txt"));
        assert_eq!(selection.selected_count(), 1);
        assert_eq!(
            selection.handle_key(&files, "end", range, FILE_LIST_WINDOW_ROWS),
            FileKeyAction::SelectionChanged
        );
        assert_eq!(selection.selected_count(), files.len());
        assert_eq!(
            selection.handle_key(&files, "up", modifiers, FILE_LIST_WINDOW_ROWS),
            FileKeyAction::SelectionChanged
        );
        assert!(selection.is_focused("/srv/delta.txt") || selection.is_focused("/srv/gamma.txt"));
        assert_eq!(
            selection.handle_key(&files, "space", modifiers, FILE_LIST_WINDOW_ROWS),
            FileKeyAction::SelectionChanged
        );
        let focused_before_open = selection.focused_path.clone().expect("focused file");
        assert_eq!(
            selection.handle_key(&files, "enter", modifiers, FILE_LIST_WINDOW_ROWS),
            FileKeyAction::Open(focused_before_open)
        );
        assert_eq!(
            selection.handle_key(&files, "escape", modifiers, FILE_LIST_WINDOW_ROWS),
            FileKeyAction::SelectionChanged
        );
        assert_eq!(selection.selected_count(), 0);

        let mut retained = files.clone();
        retained.retain(|entry| entry.name != "beta.txt" && entry.name != "delta.txt");
        selection.selected_paths.insert("/srv/beta.txt".to_owned());
        selection.selected_paths.insert("/srv/gamma.txt".to_owned());
        selection.retain_valid(&retained);
        assert!(!selection.is_selected("/srv/beta.txt"));
        assert!(selection.is_selected("/srv/gamma.txt"));
        assert!(
            selection
                .focused_path
                .as_deref()
                .is_some_and(|path| retained.iter().any(|entry| entry.path == path))
        );
    }

    #[test]
    fn directory_reconciliation_keeps_same_path_selection_and_resets_on_navigation() {
        let files = entries(4);
        let mut view = FilePaneViewState::default();
        view.selection.selected_paths.insert(files[1].path.clone());
        view.selection
            .selected_paths
            .insert("/srv/gone.txt".to_owned());
        view.selection.focused_path = Some(files[1].path.clone());
        view.reconcile(&files, true);
        assert!(view.selection.is_selected(&files[1].path));
        assert!(!view.selection.is_selected("/srv/gone.txt"));
        assert_eq!(view.selection.selected_count(), 1);

        view.reconcile(&files, false);
        assert_eq!(view.selection.selected_count(), 0);
        assert_eq!(view.window_start, 0);
        assert!(view.selection.focused_path.is_none());
    }

    #[test]
    fn large_directories_render_bounded_windows_and_keyboard_scrolls_by_page() {
        let files = entries(5_000);
        let modifiers = Modifiers::default();
        let mut view = FilePaneViewState::default();
        assert_eq!(view.visible_range(files.len()), (0, FILE_LIST_WINDOW_ROWS));
        view.scroll_by_rows(files.len(), -120);
        assert_eq!(view.window_start, 120);
        assert_eq!(
            view.visible_range(files.len()),
            (120, 120 + FILE_LIST_WINDOW_ROWS)
        );
        view.scroll_by_rows(files.len(), -100_000);
        assert_eq!(
            view.visible_range(files.len()),
            (files.len() - FILE_LIST_WINDOW_ROWS, files.len())
        );
        view.scroll_by_rows(files.len(), 100_000);
        assert_eq!(view.window_start, 0);
        assert_eq!(
            view.selection
                .handle_key(&files, "end", modifiers, FILE_LIST_WINDOW_ROWS),
            FileKeyAction::SelectionChanged
        );
        view.ensure_visible(files.len() - 1, FILE_LIST_WINDOW_ROWS);
        assert_eq!(
            view.visible_range(files.len()),
            (files.len() - FILE_LIST_WINDOW_ROWS, files.len())
        );
    }

    #[test]
    fn batch_transfer_plan_preserves_conflicts_symlinks_and_descendant_safety() {
        let source = vec![
            entry("alpha.txt", false, false),
            entry("logs", true, false),
            entry("link", false, true),
        ];
        let target = vec![entry("alpha.txt", false, false)];
        let copy = plan_file_batch_transfer(
            FileBatchTransferMode::Copy,
            &source,
            "/srv/a",
            "/srv/b",
            &target,
        );
        assert_eq!(copy[0].target_path.as_deref(), Some("/srv/b/alpha (1).txt"));
        assert_eq!(copy[1].target_path.as_deref(), Some("/srv/b/logs"));
        assert!(
            copy[2]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("符号链接"))
        );

        let move_conflict = plan_file_batch_transfer(
            FileBatchTransferMode::Move,
            &source,
            "/srv/a",
            "/srv/b",
            &target,
        );
        assert!(
            move_conflict[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("同名"))
        );

        let descendant = plan_file_batch_transfer(
            FileBatchTransferMode::Copy,
            &[entry("logs", true, false)],
            "/srv",
            "/srv/logs/archive",
            &[],
        );
        assert!(
            descendant[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("子目录"))
        );
        assert!(same_remote_directory("/srv/", "/srv"));
        assert!(remote_target_inside_source(
            "/srv/logs",
            "/srv/logs/archive"
        ));
        assert!(!remote_target_inside_source("/srv/logs", "/srv/logs2"));
    }

    #[test]
    fn batch_progress_summary_reports_failures_without_dropping_counts() {
        let mut progress = FileBatchProgress::new(4);
        progress.completed = 2;
        progress.failed = 2;
        progress.errors = vec![
            "nonempty: 目录非空".to_owned(),
            "blocked: 权限不足".to_owned(),
        ];
        assert_eq!(
            progress.summary(FileBatchKind::Delete),
            "批量删除完成 · 成功 2 · 失败 2"
        );
        let error = progress
            .error_summary(FileBatchKind::Delete)
            .expect("error");
        assert!(error.contains("2 项失败"));
        assert!(error.contains("nonempty: 目录非空"));
        assert!(error.contains("blocked: 权限不足"));
    }
}

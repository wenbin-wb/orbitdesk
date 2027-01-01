extern crate gpui_kit as gpui;

use std::cell::Cell;
use std::env;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, StyledExt as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState, Textarea, TextareaState},
    label::Label,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orbit_domain::{AuthMethod, MachineInput, SecretString};
use orbit_runtime::{
    ContainerInfo, FileNavigationState, FileRevision, HexPreview, HostKeyProbe, LineEnding,
    ListeningPort, LocalUploadFile, NativeRuntime, ProcessInfo, RouteInfo, RuntimeError,
    RuntimePaths, RuntimeStatus, SftpEntry, SystemInventory, SystemOperation, TerminalSession,
    TerminalSessionEvent, TextEncoding, TextFile, open_with_default_app, scan_upload_folder,
};
use orbit_terminal::{
    CellFlags, TerminalColor, TerminalConfig, TerminalEmulator, TerminalNamedColor,
    TerminalSearchMatch, TerminalSize, TerminalSnapshot,
};
use tokio_util::sync::CancellationToken;

use crate::model::{AppSection, BrowserAction, NodeStatus, NodeSummary, OrbitViewModel};
use crate::theme;

mod backup;
mod common;
mod dialogs;
mod files;
mod fleet;
mod forwards;
mod known_hosts;
mod logs;
mod palette;
mod settings;
mod shell;
mod snippets;
mod system;
mod terminal;
#[cfg(test)]
mod tests;

use self::backup::BackupDialog;
use self::common::*;
use self::files::*;
use self::forwards::PortForwardDialog;
use self::palette::*;
use self::shell::load_sidebar_collapsed;
use self::snippets::*;
use self::terminal::*;

gpui_kit::actions!(
    orbitdesk,
    [
        OpenCommandPalette,
        PaletteCancel,
        PaletteConfirm,
        PaletteSelectNext,
        PaletteSelectPrevious,
        ToggleSidebar
    ]
);

pub struct OrbitShell {
    pub model: OrbitViewModel,
    binding: RuntimeBinding,
    password_input: Option<Entity<InputState>>,
    unlock_error: Option<String>,
    pending_host_key: Option<(String, HostKeyProbe)>,
    host_key_error: Option<String>,
    terminal_preview: TerminalSnapshot,
    node_group_filter: Option<String>,
    search_input: Option<Entity<InputState>>,
    search_subscription: Option<Subscription>,
    node_editor: Option<NodeEditor>,
    delete_confirm: Option<DeleteConfirm>,
    terminal_tabs: Vec<LiveTerminal>,
    active_terminal: Option<u64>,
    next_terminal_id: u64,
    file_browser: Option<FileBrowser>,
    file_editor: Option<FileEditor>,
    hex_viewer: Option<HexViewer>,
    backup_dialog: Option<BackupDialog>,
    forward_dialog: Option<PortForwardDialog>,
    system_action: Option<SystemActionConfirm>,
    system_state: Option<SystemState>,
    command_palette: Option<CommandPalette>,
    shell_focus: Option<FocusHandle>,
    sidebar_collapsed: bool,
    snippets: Vec<SnippetEntry>,
    next_snippet_id: u64,
    snippet_name_input: Option<Entity<InputState>>,
    snippet_command_input: Option<Entity<InputState>>,
    snippet_editing: Option<u64>,
    snippet_error: Option<String>,
    host_view: HostViewMode,
    log_tab: Option<u64>,
    system_auto_refresh: bool,
    system_refresh_generation: u64,
    terminal_font_size: f32,
    log_status: Option<String>,
    known_host_reset_confirm: Option<String>,
    settings_open: bool,
    snippet_confirm_run: Option<u64>,
    snippet_confirm_delete: Option<u64>,
    window_bounds_subscription: Option<Subscription>,
    log_clear_confirm: Option<u64>,
    log_filter_input: Option<Entity<InputState>>,
    log_filter_subscription: Option<Subscription>,
    snippet_search_input: Option<Entity<InputState>>,
    snippet_search_subscription: Option<Subscription>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostViewMode {
    List,
    Grid,
}

struct CommandPalette {
    input: Entity<InputState>,
    _subscription: Subscription,
    previous_focus: Option<FocusHandle>,
    selected: usize,
}

#[derive(Clone)]
struct PaletteCommand {
    id: String,
    label: String,
    detail: String,
    action: PaletteAction,
}

#[derive(Clone, Copy)]
enum PaletteAction {
    Section(AppSection),
    SelectNode(usize),
    NewNode,
    EditSelected,
    DeleteSelected,
    OpenTerminal,
    OpenIntranet,
    ProbeHostKey,
    RefreshWorkspace,
    RefreshFiles,
    RefreshSystem,
    ExportBackup,
    RestoreBackup,
    PortForwards,
    ToggleSidebar,
    OpenSettings,
}

struct SystemState {
    node_id: String,
    node_name: String,
    loading: bool,
    error: Option<String>,
    inventory: Option<SystemInventory>,
}

struct SystemActionConfirm {
    node_id: String,
    node_name: String,
    operation: SystemOperation,
    error: Option<String>,
    busy: bool,
}

struct FileBrowser {
    node_id: String,
    node_name: String,
    path: String,
    parent: Option<String>,
    entries: Vec<SftpEntry>,
    loading: bool,
    error: Option<String>,
    status: Option<String>,
    busy: Option<String>,
    uploads: Vec<UploadTask>,
    next_upload_id: u64,
    active_upload: Option<u64>,
    file_action: Option<FileAction>,
    clipboard: Option<FileClipboard>,
    sort: FileSort,
    bookmarks: Vec<String>,
    recent_directories: Vec<String>,
    navigation_loaded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FileSort {
    #[default]
    Name,
    Size,
    Modified,
}

impl FileSort {
    fn next(self) -> Self {
        match self {
            Self::Name => Self::Size,
            Self::Size => Self::Modified,
            Self::Modified => Self::Name,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Name => "名称",
            Self::Size => "大小",
            Self::Modified => "时间",
        }
    }
}

enum FileAction {
    NewFolder {
        input: Entity<InputState>,
        error: Option<String>,
        busy: bool,
    },
    Rename {
        entry: SftpEntry,
        input: Entity<InputState>,
        error: Option<String>,
        busy: bool,
    },
    Permissions {
        entry: SftpEntry,
        input: Entity<InputState>,
        error: Option<String>,
        busy: bool,
    },
    Delete {
        entry: SftpEntry,
        error: Option<String>,
        busy: bool,
    },
}

struct FileClipboard {
    source: SftpEntry,
    mode: FileClipboardMode,
    busy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileClipboardMode {
    Copy,
    Cut,
}

struct UploadTask {
    id: u64,
    local_path: PathBuf,
    local_name: String,
    remote_path: String,
    progress: Arc<Mutex<UploadProgress>>,
    cancel: CancellationToken,
    status: UploadTaskStatus,
}

#[derive(Clone, PartialEq, Eq)]
enum UploadTaskStatus {
    Queued,
    Uploading,
    Done { bytes: u64 },
    Failed(String),
    Cancelled,
}

#[derive(Default)]
struct UploadProgress {
    sent: u64,
    total: Option<u64>,
}

struct FileEditor {
    node_id: String,
    path: String,
    name: String,
    input: Entity<EditorState>,
    original: String,
    revision: Option<FileRevision>,
    encoding: TextEncoding,
    line_ending: LineEnding,
    save_as: Option<SaveAsState>,
    loading: bool,
    saving: bool,
    error: Option<String>,
    conflict: bool,
    status: Option<String>,
    confirm_close: bool,
    _subscription: Subscription,
}

struct SaveAsState {
    input: Entity<InputState>,
    error: Option<String>,
    saving: bool,
}

struct HexViewer {
    node_id: String,
    path: String,
    name: String,
    loading: bool,
    error: Option<String>,
    preview: Option<HexPreview>,
}

#[derive(Clone, PartialEq, Eq)]
enum TerminalStatus {
    Connecting,
    Connected,
    Closed,
    Failed(String),
}

struct LiveTerminal {
    id: u64,
    node_id: String,
    node_name: String,
    endpoint: String,
    emulator: TerminalEmulator,
    snapshot: TerminalSnapshot,
    scroll_remainder: f32,
    session: Option<TerminalSession>,
    status: TerminalStatus,
    focus: FocusHandle,
    grid_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    selection: Option<TerminalSelection>,
    search: Option<TerminalSearch>,
    pending_commands: Vec<String>,
    output_log: String,
    output_log_chars: usize,
    output_log_truncated: bool,
    session_generation: u64,
}

struct TerminalSearch {
    input: Entity<InputState>,
    _subscription: Subscription,
    query: String,
    matches: Vec<TerminalSearchMatch>,
    active: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TerminalSelection {
    anchor: (usize, usize),
    focus: (usize, usize),
}

impl TerminalSelection {
    fn ordered(self) -> ((usize, usize), (usize, usize)) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }
}

type HostEntry<'a> = (usize, &'a NodeSummary);
type HostGroup<'a> = (usize, String, Vec<HostEntry<'a>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthMethodChoice {
    Password,
    Key,
}

impl AuthMethodChoice {
    fn label(self) -> &'static str {
        match self {
            Self::Password => "密码登录",
            Self::Key => "私钥认证",
        }
    }

    fn from_auth_method(method: AuthMethod) -> Self {
        match method {
            AuthMethod::Password => Self::Password,
            AuthMethod::Key => Self::Key,
        }
    }

    fn as_auth_method(self) -> AuthMethod {
        match self {
            Self::Password => AuthMethod::Password,
            Self::Key => AuthMethod::Key,
        }
    }
}

#[derive(Clone)]
enum NodeEditorMode {
    Create,
    Edit { id: String },
}

struct NodeEditor {
    mode: NodeEditorMode,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    key_material: Entity<TextareaState>,
    key_path: Entity<InputState>,
    proxy_jump: Entity<InputState>,
    group: Entity<InputState>,
    remark: Entity<InputState>,
    auth_method: AuthMethodChoice,
    original_auth: AuthMethodChoice,
    has_credential: bool,
    error: Option<String>,
    reset_host_key_confirm: bool,
}

struct DeleteConfirm {
    node: NodeSummary,
    error: Option<String>,
}

#[derive(Clone)]
enum RuntimeBinding {
    Demo,
    Open { runtime: NativeRuntime },
    Locked { runtime: NativeRuntime },
    Failed { message: String },
}

impl Default for OrbitShell {
    fn default() -> Self {
        Self::new()
    }
}

impl OrbitShell {
    pub fn new() -> Self {
        let mut shell = Self {
            model: OrbitViewModel::demo(),
            binding: RuntimeBinding::Demo,
            password_input: None,
            unlock_error: None,
            pending_host_key: None,
            host_key_error: None,
            terminal_preview: demo_terminal_snapshot(),
            node_group_filter: None,
            search_input: None,
            search_subscription: None,
            node_editor: None,
            delete_confirm: None,
            terminal_tabs: Vec::new(),
            active_terminal: None,
            next_terminal_id: 1,
            file_browser: None,
            file_editor: None,
            hex_viewer: None,
            backup_dialog: None,
            forward_dialog: None,
            system_action: None,
            system_state: None,
            command_palette: None,
            shell_focus: None,
            sidebar_collapsed: false,
            snippets: demo_snippets(),
            next_snippet_id: 4,
            snippet_name_input: None,
            snippet_command_input: None,
            snippet_editing: None,
            snippet_error: None,
            host_view: HostViewMode::List,
            log_tab: None,
            system_auto_refresh: true,
            system_refresh_generation: 0,
            terminal_font_size: 12.5,
            log_status: None,
            known_host_reset_confirm: None,
            settings_open: false,
            snippet_confirm_run: None,
            snippet_confirm_delete: None,
            window_bounds_subscription: None,
            log_clear_confirm: None,
            log_filter_input: None,
            log_filter_subscription: None,
            snippet_search_input: None,
            snippet_search_subscription: None,
        };
        if let Ok(section) = env::var("ORBITDESK_PREVIEW_SECTION")
            && let Some(section) = preview_section(&section)
        {
            shell.model.select_section(section);
        }
        if let Ok(index) = env::var("ORBITDESK_PREVIEW_NODE")
            && let Ok(index) = index.parse::<usize>()
        {
            shell.model.select_node(index);
        }
        if env::var("ORBITDESK_PREVIEW_SIDEBAR").is_ok_and(|value| value == "collapsed") {
            shell.sidebar_collapsed = true;
        }
        if env::var("ORBITDESK_PREVIEW_HOST_VIEW").is_ok_and(|value| value == "grid") {
            shell.host_view = HostViewMode::Grid;
        }
        if env::var("ORBITDESK_PREVIEW_SETTINGS").is_ok_and(|value| value == "1") {
            shell.settings_open = true;
        }
        shell
    }

    pub fn from_runtime(
        runtime: NativeRuntime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        match runtime.status() {
            Ok(status) if status.is_locked() => {
                let password_input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("输入工作区密码")
                });
                Self {
                    model: empty_locked_model(),
                    binding: RuntimeBinding::Locked { runtime },
                    password_input: Some(password_input),
                    unlock_error: None,
                    pending_host_key: None,
                    host_key_error: None,
                    terminal_preview: demo_terminal_snapshot(),
                    node_group_filter: None,
                    search_input: None,
                    search_subscription: None,
                    node_editor: None,
                    delete_confirm: None,
                    terminal_tabs: Vec::new(),
                    active_terminal: None,
                    next_terminal_id: 1,
                    file_browser: None,
                    file_editor: None,
                    hex_viewer: None,
                    backup_dialog: None,
                    forward_dialog: None,
                    system_action: None,
                    system_state: None,
                    command_palette: None,
                    shell_focus: None,
                    sidebar_collapsed: false,
                    snippets: Vec::new(),
                    next_snippet_id: 1,
                    snippet_name_input: None,
                    snippet_command_input: None,
                    snippet_editing: None,
                    snippet_error: None,
                    host_view: HostViewMode::List,
                    log_tab: None,
                    system_auto_refresh: false,
                    system_refresh_generation: 0,
                    terminal_font_size: 12.5,
                    log_status: None,
                    known_host_reset_confirm: None,
                    settings_open: false,
                    snippet_confirm_run: None,
                    snippet_confirm_delete: None,
                    window_bounds_subscription: None,
                    log_clear_confirm: None,
                    log_filter_input: None,
                    log_filter_subscription: None,
                    snippet_search_input: None,
                    snippet_search_subscription: None,
                }
            }
            Ok(_) => {
                let model = model_from_runtime(&runtime);
                let snippets = load_snippets(&runtime);
                let next_snippet_id = next_snippet_id(&snippets);
                let sidebar_collapsed = load_sidebar_collapsed(&runtime);
                let system_auto_refresh = runtime
                    .settings_blocking()
                    .ok()
                    .map(|settings| settings.auto_refresh_enabled())
                    .unwrap_or(true);
                let terminal_font_size = runtime
                    .settings_blocking()
                    .ok()
                    .and_then(|settings| {
                        settings
                            .extra
                            .get("ui.terminalFontSize")
                            .and_then(serde_json::Value::as_f64)
                    })
                    .map(|size| size as f32)
                    .filter(|size| (9.0..=20.0).contains(size))
                    .unwrap_or(12.5);
                let mut shell = Self {
                    model,
                    binding: RuntimeBinding::Open { runtime },
                    password_input: None,
                    unlock_error: None,
                    pending_host_key: None,
                    host_key_error: None,
                    terminal_preview: demo_terminal_snapshot(),
                    node_group_filter: None,
                    search_input: None,
                    search_subscription: None,
                    node_editor: None,
                    delete_confirm: None,
                    terminal_tabs: Vec::new(),
                    active_terminal: None,
                    next_terminal_id: 1,
                    file_browser: None,
                    file_editor: None,
                    hex_viewer: None,
                    backup_dialog: None,
                    forward_dialog: None,
                    system_action: None,
                    system_state: None,
                    command_palette: None,
                    shell_focus: None,
                    sidebar_collapsed,
                    snippets,
                    next_snippet_id,
                    snippet_name_input: None,
                    snippet_command_input: None,
                    snippet_editing: None,
                    snippet_error: None,
                    host_view: HostViewMode::List,
                    log_tab: None,
                    system_auto_refresh,
                    system_refresh_generation: 0,
                    terminal_font_size,
                    log_status: None,
                    known_host_reset_confirm: None,
                    settings_open: false,
                    snippet_confirm_run: None,
                    snippet_confirm_delete: None,
                    window_bounds_subscription: None,
                    log_clear_confirm: None,
                    log_filter_input: None,
                    log_filter_subscription: None,
                    snippet_search_input: None,
                    snippet_search_subscription: None,
                };
                if shell.system_auto_refresh {
                    shell.start_system_auto_refresh(cx);
                }
                shell
            }
            Err(error) => Self::from_startup_error(error.to_string()),
        }
    }

    pub fn from_startup_error(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            model: OrbitViewModel::from_machines(&[]),
            binding: RuntimeBinding::Failed { message },
            password_input: None,
            unlock_error: None,
            pending_host_key: None,
            host_key_error: None,
            terminal_preview: demo_terminal_snapshot(),
            node_group_filter: None,
            search_input: None,
            search_subscription: None,
            node_editor: None,
            delete_confirm: None,
            terminal_tabs: Vec::new(),
            active_terminal: None,
            next_terminal_id: 1,
            file_browser: None,
            file_editor: None,
            hex_viewer: None,
            backup_dialog: None,
            forward_dialog: None,
            system_action: None,
            system_state: None,
            command_palette: None,
            shell_focus: None,
            sidebar_collapsed: false,
            snippets: Vec::new(),
            next_snippet_id: 1,
            snippet_name_input: None,
            snippet_command_input: None,
            snippet_editing: None,
            snippet_error: None,
            host_view: HostViewMode::List,
            log_tab: None,
            system_auto_refresh: false,
            system_refresh_generation: 0,
            terminal_font_size: 12.5,
            log_status: None,
            known_host_reset_confirm: None,
            settings_open: false,
            snippet_confirm_run: None,
            snippet_confirm_delete: None,
            window_bounds_subscription: None,
            log_clear_confirm: None,
            log_filter_input: None,
            log_filter_subscription: None,
            snippet_search_input: None,
            snippet_search_subscription: None,
        }
    }

    pub fn is_runtime_open(&self) -> bool {
        matches!(self.binding, RuntimeBinding::Open { .. })
    }

    pub fn runtime_status(&self) -> Option<RuntimeStatus> {
        match &self.binding {
            RuntimeBinding::Open { runtime } | RuntimeBinding::Locked { runtime } => {
                runtime.status().ok()
            }
            RuntimeBinding::Demo | RuntimeBinding::Failed { .. } => None,
        }
    }

    fn workspace_hint(&self) -> String {
        match &self.binding {
            RuntimeBinding::Demo => "SQLite · 本地加密 · 离线优先".to_owned(),
            RuntimeBinding::Open { runtime } | RuntimeBinding::Locked { runtime } => {
                runtime.paths().data_dir.display().to_string()
            }
            RuntimeBinding::Failed { .. } => "请检查数据目录权限后重新启动".to_owned(),
        }
    }

    fn refresh_model(&mut self, cx: &mut Context<Self>) {
        match self.binding.clone() {
            RuntimeBinding::Demo => {
                self.model = OrbitViewModel::demo();
            }
            RuntimeBinding::Open { runtime } => {
                self.model = model_from_runtime(&runtime);
            }
            RuntimeBinding::Locked { .. } | RuntimeBinding::Failed { .. } => {}
        }
        cx.notify();
    }

    fn try_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let runtime = match &self.binding {
            RuntimeBinding::Locked { runtime } => runtime.clone(),
            _ => return,
        };
        let password = self
            .password_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default();
        match runtime.unlock(&password) {
            Ok(status) if status.is_open() => {
                if let Some(input) = &self.password_input {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                self.model = model_from_runtime(&runtime);
                self.binding = RuntimeBinding::Open { runtime };
                self.unlock_error = None;
                cx.notify();
            }
            Ok(_) => {
                self.unlock_error = Some("工作区仍处于锁定状态。".to_owned());
                cx.notify();
            }
            Err(error) => {
                self.unlock_error = Some(unlock_error_message(&error));
                cx.notify();
            }
        }
    }

    fn open_runtime(&self) -> Option<NativeRuntime> {
        match &self.binding {
            RuntimeBinding::Open { runtime } => Some(runtime.clone()),
            RuntimeBinding::Demo
            | RuntimeBinding::Locked { .. }
            | RuntimeBinding::Failed { .. } => None,
        }
    }

    fn select_node(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.model.selected_node != Some(index)
            && self
                .file_editor
                .as_ref()
                .is_some_and(|editor| editor.input.read(cx).value() != editor.original)
        {
            self.model.activity = "当前文件有未保存修改，请先保存或关闭编辑器。".to_owned();
            cx.notify();
            return;
        }
        if self.model.select_node(index) {
            self.host_key_error = None;
            if self.model.active_section == AppSection::Files && self.is_runtime_open() {
                self.file_browser = None;
                self.file_editor = None;
                self.hex_viewer = None;
                self.open_files_for_selected(cx);
            }
            if self.model.active_section == AppSection::System && self.is_runtime_open() {
                self.system_state = None;
                self.open_system_for_selected(cx);
            }
            cx.notify();
        }
    }

    fn enter_section(&mut self, section: AppSection, window: &mut Window, cx: &mut Context<Self>) {
        self.model.select_section(section);
        match section {
            AppSection::Terminal => self.open_terminal_for_selected(window, cx),
            AppSection::Files => self.open_files_for_selected(cx),
            AppSection::System => self.open_system_for_selected(cx),
            AppSection::Fleet
            | AppSection::Ai
            | AppSection::Snippets
            | AppSection::Logs
            | AppSection::KnownHosts => {}
        }
        cx.notify();
    }

    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.model.active_section {
            AppSection::Fleet => self.fleet_view(cx),
            AppSection::Terminal => self.terminal_view(cx),
            AppSection::Files => self.files_view(cx),
            AppSection::System => self.system_view(cx),
            AppSection::Logs => self.logs_view(cx),
            AppSection::KnownHosts => self.known_hosts_view(cx),
            AppSection::Ai => self.module_page(AppSection::Ai, cx),
            AppSection::Snippets => self.snippets_view(cx),
        }
    }
}

impl Render for OrbitShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.binding {
            RuntimeBinding::Locked { .. } => v_flex()
                .size_full()
                .bg(theme::canvas())
                .child(
                    TitleBar::new()
                        .h(px(42.))
                        .bg(theme::canvas())
                        .border_color(theme::canvas()),
                )
                .child(v_flex().flex_1().min_h_0().child(self.locked_view(cx)))
                .into_any_element(),
            RuntimeBinding::Failed { message } => v_flex()
                .size_full()
                .bg(theme::canvas())
                .child(
                    TitleBar::new()
                        .h(px(42.))
                        .bg(theme::canvas())
                        .border_color(theme::canvas()),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .child(self.failed_view(message, cx)),
                )
                .into_any_element(),
            RuntimeBinding::Demo | RuntimeBinding::Open { .. } => {
                let shell_focus = match self.shell_focus.clone() {
                    Some(focus) => focus,
                    None => {
                        let focus = cx.focus_handle();
                        self.shell_focus = Some(focus.clone());
                        focus
                    }
                };
                if self.window_bounds_subscription.is_none() {
                    let subscription = cx.observe_window_bounds(window, |this, window, cx| {
                        this.sync_terminal_sizes(window, cx);
                    });
                    self.window_bounds_subscription = Some(subscription);
                }
                if self.search_input.is_none() {
                    let input = cx.new(|cx| {
                        InputState::new(window, cx).placeholder("搜索主机、地址、用户或分组…")
                    });
                    let subscription = cx.subscribe(&input, |_this, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    });
                    self.search_input = Some(input);
                    self.search_subscription = Some(subscription);
                }
                if self.snippet_name_input.is_none() {
                    let name = cx.new(|cx| InputState::new(window, cx).placeholder("名称（可选）"));
                    let command =
                        cx.new(|cx| InputState::new(window, cx).placeholder("命令，例如 df -h"));
                    self.snippet_name_input = Some(name);
                    self.snippet_command_input = Some(command);
                }
                if self.log_filter_input.is_none() {
                    let input = cx.new(|cx| InputState::new(window, cx).placeholder("过滤日志行…"));
                    let subscription = cx.subscribe(&input, |_this, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    });
                    self.log_filter_input = Some(input);
                    self.log_filter_subscription = Some(subscription);
                }
                if self.snippet_search_input.is_none() {
                    let input =
                        cx.new(|cx| InputState::new(window, cx).placeholder("搜索快捷指令…"));
                    let subscription = cx.subscribe(&input, |_this, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    });
                    self.snippet_search_input = Some(input);
                    self.snippet_search_subscription = Some(subscription);
                }
                let mut root = v_flex()
                    .id("orbit-shell")
                    .relative()
                    .size_full()
                    .bg(theme::canvas())
                    .text_color(theme::text_body())
                    .font_family(cx.theme().font_family.clone())
                    .track_focus(&shell_focus)
                    .key_context("OrbitShell")
                    .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
                        this.open_command_palette(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                        this.sidebar_collapsed = !this.sidebar_collapsed;
                        this.persist_sidebar_collapsed();
                        cx.notify();
                    }))
                    .child(self.top_bar(cx))
                    .child(
                        h_flex().flex_1().min_h_0().child(self.sidebar(cx)).child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .pr(px(8.))
                                .pb(px(8.))
                                .child(
                                    v_flex()
                                        .relative()
                                        .size_full()
                                        .overflow_hidden()
                                        .rounded(px(10.))
                                        .border_1()
                                        .border_color(theme::panel_stroke())
                                        .bg(theme::canvas())
                                        .child(self.content(cx)),
                                ),
                        ),
                    );
                if let Some(palette) = self.command_palette.as_ref() {
                    root = root.child(self.command_palette_overlay(palette, cx));
                } else if let Some(dialog) = self.backup_dialog.as_ref() {
                    root = root.child(self.backup_dialog_overlay(dialog, window, cx));
                } else if let Some(dialog) = self.forward_dialog.as_ref() {
                    root = root.child(self.forward_dialog_overlay(dialog, cx));
                } else if let Some(confirm) = self.system_action.as_ref() {
                    root = root.child(self.system_action_overlay(confirm, cx));
                } else if let Some(editor) = self.node_editor.as_ref() {
                    root = root.child(self.node_editor_overlay(editor, cx));
                } else if let Some(confirm) = self.delete_confirm.as_ref() {
                    root = root.child(self.delete_confirm_overlay(confirm, cx));
                } else if self.settings_open {
                    root = root.child(self.settings_overlay(cx));
                }
                root.into_any_element()
            }
        }
    }
}

pub fn run() {
    let startup = native_data_dir().map(|directory| {
        NativeRuntime::open(RuntimePaths::for_data_dir(directory))
            .map_err(|error| error.to_string())
    });
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::install(cx);
            bind_command_keys(cx);
            cx.set_window_appearance(Some(WindowAppearance::Dark));
            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            let mut window_options = TitleBar::window_options();
            window_options.window_bounds = Some(WindowBounds::Windowed(bounds));
            #[cfg(target_os = "macos")]
            let traffic_light_position = Some(point(px(16.), px(15.)));
            #[cfg(not(target_os = "macos"))]
            let traffic_light_position = None;
            window_options.titlebar = Some(TitlebarOptions {
                title: Some("OrbitDesk".into()),
                appears_transparent: true,
                traffic_light_position,
            });
            window_options.app_id = Some("com.orbitdesk.desktop".into());
            window_options.window_min_size = Some(size(px(1120.), px(700.)));
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                let shell = match startup.clone() {
                    Some(Ok(runtime)) => cx.new(|cx| OrbitShell::from_runtime(runtime, window, cx)),
                    Some(Err(message)) => cx.new(|_| OrbitShell::from_startup_error(message)),
                    None => cx.new(|_| OrbitShell::new()),
                };
                let shell_focus = shell.update(cx, |shell, cx| {
                    shell
                        .shell_focus
                        .get_or_insert_with(|| cx.focus_handle())
                        .clone()
                });
                shell_focus.focus(window, cx);
                if let Ok(section) = env::var("ORBITDESK_PREVIEW_SECTION")
                    && let Some(section) = preview_section(&section)
                {
                    shell.update(cx, |shell, cx| {
                        shell.model.select_section(section);
                        cx.notify();
                    });
                }
                if let Ok(dialog) = env::var("ORBITDESK_PREVIEW_DIALOG") {
                    match dialog.as_str() {
                        "create" => {
                            shell.update(cx, |shell, cx| shell.open_create_node(window, cx));
                        }
                        "edit" => {
                            if let Some(node) = shell.read(cx).model.selected().cloned() {
                                shell.update(cx, |shell, cx| {
                                    shell.open_edit_node(&node, window, cx);
                                });
                            }
                        }
                        "delete" => {
                            if let Some(node) = shell.read(cx).model.selected().cloned() {
                                shell.update(cx, |shell, cx| {
                                    shell.request_delete_node(node, cx);
                                });
                            }
                        }
                        _ => {}
                    }
                }
                if env::var("ORBITDESK_PREVIEW_TERMINAL").is_ok_and(|value| value == "start") {
                    shell.update(cx, |shell, cx| {
                        if shell.model.selected().is_some() {
                            shell.model.select_section(AppSection::Terminal);
                            shell.open_terminal_for_selected(window, cx);
                        }
                    });
                }
                if env::var("ORBITDESK_PREVIEW_PALETTE").is_ok_and(|value| value == "1") {
                    shell.update(cx, |shell, cx| {
                        shell.open_command_palette(window, cx);
                    });
                }
                shell
            })
            .detach_and_log_err(cx);
        });
}

fn native_data_dir() -> Option<PathBuf> {
    if let Some(value) = env::var_os("ORBITDESK_NATIVE_DATA_DIR").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(value));
    }
    let mut arguments = env::args().skip(1);
    while let Some(argument) = arguments.next() {
        if argument == "--data-dir" {
            return arguments.next().map(PathBuf::from);
        }
        if let Some(value) = argument.strip_prefix("--data-dir=") {
            return (!value.is_empty()).then(|| PathBuf::from(value));
        }
    }
    None
}

fn preview_section(value: &str) -> Option<AppSection> {
    match value {
        "terminal" => Some(AppSection::Terminal),
        "files" => Some(AppSection::Files),
        "system" => Some(AppSection::System),
        "logs" => Some(AppSection::Logs),
        "known-hosts" => Some(AppSection::KnownHosts),
        "ai" => Some(AppSection::Ai),
        "snippets" => Some(AppSection::Snippets),
        _ => None,
    }
}

fn empty_locked_model() -> OrbitViewModel {
    let mut model = OrbitViewModel::from_machines(&[]);
    model.activity = "工作区已锁定 · 等待输入密码".to_owned();
    model
}

fn model_from_runtime(runtime: &NativeRuntime) -> OrbitViewModel {
    match runtime.list_nodes_blocking() {
        Ok(nodes) => OrbitViewModel::from_machines(&nodes),
        Err(error) => {
            let mut model = OrbitViewModel::from_machines(&[]);
            model.activity = format!("节点加载失败 ({}): {error}", error.code());
            model
        }
    }
}

fn unlock_error_message(error: &RuntimeError) -> String {
    match error {
        RuntimeError::PasswordIncorrect => "密码不正确，请重试。".to_owned(),
        RuntimeError::DataKeyMissing => {
            "找不到旧版工作区密钥文件，无法升级保险库，数据保持未修改。".to_owned()
        }
        _ => format!("解锁失败 ({}): {error}", error.code()),
    }
}

extern crate gpui_kit as gpui;

use std::cell::{Cell, RefCell};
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
use orbit_domain::{AuthMethod, MachineInput, MachineProtocol, SecretString};
use orbit_runtime::{
    ArchiveCompressRequest, ArchiveExtractRequest, ArchiveFormat, BatchRenamePlan, BatchRenameRule,
    ContainerInfo, FileNavigationState, FileRevision, FileSearchExportFormat, HexPreview,
    HostKeyProbe, LineEnding, ListeningPort, LocalShellSpec, LocalTerminalSession, LocalUploadFile,
    NativeRuntime, ProcessInfo, RemoteDownloadRequest, RemoteSearchEntry, RemoteSearchEntryKind,
    RemoteSearchQuery, RouteInfo, RuntimeError, RuntimePaths, RuntimeStatus, SftpEntry,
    SystemInventory, SystemOperation, TelnetSession, TelnetSessionEvent, TerminalAuthPrompt,
    TerminalSession, TerminalSessionEvent, TextEncoding, TextFile, detect_local_shell_spec,
    open_local_terminal_session, open_with_default_app, scan_upload_folder,
};
use orbit_terminal::{
    CellFlags, CommandBlock, CommandBlockStatus, TerminalColor, TerminalConfig, TerminalEmulator,
    TerminalNamedColor, TerminalSearchMatch, TerminalSize, TerminalSnapshot,
};
use tokio_util::sync::CancellationToken;

use crate::model::{AppSection, BrowserAction, NodeStatus, NodeSummary, OrbitViewModel};
use crate::theme;

mod ai;
mod apps;
mod backup;
mod common;
mod desktop;
mod dialogs;
mod diff;
mod file_tools;
mod files;
mod fleet;
mod forwards;
mod known_hosts;
mod logs;
mod notes;
mod palette;
mod proxies;
mod remote_desktop;
mod settings;
mod shell;
mod snippets;
mod sync;
mod system;
mod terminal;
#[cfg(test)]
mod tests;
mod trash;

use self::ai::*;
use self::apps::*;
use self::backup::BackupDialog;
use self::common::*;
use self::desktop::*;
use self::file_tools::*;
use self::files::*;
use self::fleet::IntranetDialog;
use self::forwards::PortForwardDialog;
use self::notes::*;
use self::palette::*;
use self::proxies::*;
use self::remote_desktop::RemoteDesktopWorkbench;
use self::settings::{DownloadRetentionUi, McpSettingsUi};
use self::shell::load_sidebar_collapsed;
use self::snippets::*;
use self::sync::SyncWorkbench;
use self::terminal::*;
use self::trash::*;

gpui_kit::actions!(
    orbitdesk,
    [
        AppLauncherCancel,
        AppLauncherConfirm,
        AppLauncherSelectNext,
        AppLauncherSelectPrevious,
        DesktopOverlayClose,
        OpenCommandPalette,
        OpenAppLauncher,
        OpenNotificationCenter,
        OpenShortcutHelp,
        PaletteCancel,
        PaletteConfirm,
        PaletteSelectNext,
        PaletteSelectPrevious,
        ToggleSidebar
    ]
);

pub struct OrbitShell {
    pub model: OrbitViewModel,
    ai: AiWorkbench,
    apps: AppsWorkbench,
    notes: NotesWorkbench,
    trash: TrashWorkbench,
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
    desktop: DesktopState,
    appearance_subscription: Option<Subscription>,
    terminal_tabs: Vec<LiveTerminal>,
    active_terminal: Option<u64>,
    next_terminal_id: u64,
    terminal_layout: TerminalLayoutState,
    terminal_triggers: TerminalTriggerWorkbench,
    file_browser: Option<FileBrowser>,
    file_workspace: FileWorkspaceState,
    file_tools_dialog: Option<FileToolsDialog>,
    file_editor: Option<FileEditor>,
    hex_viewer: Option<HexViewer>,
    backup_dialog: Option<BackupDialog>,
    sync_workbench: SyncWorkbench,
    remote_desktop: RemoteDesktopWorkbench,
    forward_dialog: Option<PortForwardDialog>,
    proxy_dialog: Option<ProxyDialog>,
    system_action: Option<SystemActionConfirm>,
    network_config_editor: Option<system::NetworkConfigEditor>,
    system_controls: system::SystemControls,
    system_state: Option<SystemState>,
    command_palette: Option<CommandPalette>,
    shell_focus: Option<FocusHandle>,
    sidebar_collapsed: bool,
    intranet_dialog: Option<IntranetDialog>,
    snippets: Vec<SnippetEntry>,
    next_snippet_id: u64,
    snippet_name_input: Option<Entity<InputState>>,
    snippet_command_input: Option<Entity<InputState>>,
    snippet_group_input: Option<Entity<InputState>>,
    snippet_editing: Option<u64>,
    snippet_error: Option<String>,
    host_view: HostViewMode,
    log_tab: Option<u64>,
    system_auto_refresh: bool,
    system_refresh_generation: u64,
    terminal_font_size: f32,
    local_terminal_profile: LocalTerminalProfile,
    local_terminal_dialog: Option<LocalTerminalSettingsDialog>,
    log_status: Option<String>,
    known_host_reset_confirm: Option<String>,
    settings_open: bool,
    mcp_settings: McpSettingsUi,
    download_policy: DownloadRetentionUi,
    snippet_confirm_run: Option<u64>,
    snippet_confirm_delete: Option<u64>,
    snippet_variable_dialog: Option<SnippetVariableDialog>,
    window_bounds_subscription: Option<Subscription>,
    log_clear_confirm: Option<u64>,
    log_filter_input: Option<Entity<InputState>>,
    log_filter_subscription: Option<Subscription>,
    system_log_filter_input: Option<Entity<InputState>>,
    system_log_filter_subscription: Option<Subscription>,
    system_process_filter_input: Option<Entity<InputState>>,
    system_process_filter_subscription: Option<Subscription>,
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
    OpenFiles,
    OpenLocalTerminal,
    OpenLocalTerminalSettings,
    OpenIntranet,
    ProbeHostKey,
    RefreshWorkspace,
    RefreshFiles,
    RefreshSystem,
    ExportBackup,
    RestoreBackup,
    PortForwards,
    Proxies,
    OpenAppLauncher,
    OpenNotifications,
    OpenDesktopApps,
    OpenShortcutHelp,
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
    protocol: MachineProtocol,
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
        recursive: bool,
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
    merge: Option<EditorMergeState>,
    diff_visible: bool,
    diff_cache: RefCell<Option<EditorDiffCache>>,
    goto_line: Option<GoToLineState>,
    _subscription: Subscription,
    _render_subscription: Subscription,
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum TerminalStatus {
    Connecting,
    Connected,
    Closed,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TerminalKind {
    Ssh,
    Telnet,
    Local,
}

struct LiveTerminal {
    id: u64,
    node_id: String,
    node_name: String,
    endpoint: String,
    kind: TerminalKind,
    emulator: TerminalEmulator,
    snapshot: TerminalSnapshot,
    scroll_remainder: f32,
    session: Option<TerminalSession>,
    telnet_session: Option<TelnetSession>,
    local_session: Option<LocalTerminalSession>,
    local_spec: Option<LocalShellSpec>,
    status: TerminalStatus,
    focus: FocusHandle,
    grid_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    selection: Option<TerminalSelection>,
    search: Option<TerminalSearch>,
    command_drawer_open: bool,
    pending_commands: Vec<String>,
    output_log: String,
    output_log_chars: usize,
    output_log_truncated: bool,
    output_tail: String,
    sensitive_prompt_active: bool,
    auth_prompt: Option<TerminalAuthPromptUi>,
    session_generation: u64,
}

struct TerminalAuthPromptUi {
    prompt: TerminalAuthPrompt,
    answers: Vec<SecretString>,
    cursors: Vec<usize>,
    active: usize,
}

impl TerminalAuthPromptUi {
    fn new(prompt: TerminalAuthPrompt) -> Self {
        let field_count = prompt.prompts.len();
        Self {
            prompt,
            answers: vec![SecretString::default(); field_count],
            cursors: vec![0; field_count],
            active: 0,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
struct LocalTerminalProfile {
    shell: String,
    cwd: String,
    args: Vec<String>,
    env: Vec<LocalEnvSetting>,
}

impl std::fmt::Debug for LocalTerminalProfile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalTerminalProfile")
            .field("shell", &self.shell)
            .field("cwd", &self.cwd)
            .field("args", &self.args)
            .field(
                "env_keys",
                &self
                    .env
                    .iter()
                    .map(|entry| entry.key.as_str())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct LocalEnvSetting {
    key: String,
    value: String,
    sensitive: bool,
}

impl std::fmt::Debug for LocalEnvSetting {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalEnvSetting")
            .field("key", &self.key)
            .field(
                "value",
                &if self.sensitive {
                    "[REDACTED]"
                } else {
                    "[ENV]"
                },
            )
            .field("sensitive", &self.sensitive)
            .finish()
    }
}

struct LocalTerminalSettingsDialog {
    shell: Entity<InputState>,
    cwd: Entity<InputState>,
    args: Entity<TextareaState>,
    env: Entity<TextareaState>,
    error: Option<String>,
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
    Agent,
    KeyboardInteractive,
}

impl AuthMethodChoice {
    fn label(self) -> &'static str {
        match self {
            Self::Password => "密码登录",
            Self::Key => "私钥认证",
            Self::Agent => "SSH Agent",
            Self::KeyboardInteractive => "Keyboard-interactive / MFA",
        }
    }

    fn from_auth_method(method: AuthMethod) -> Self {
        match method {
            AuthMethod::Password => Self::Password,
            AuthMethod::Key => Self::Key,
            AuthMethod::Agent => Self::Agent,
            AuthMethod::KeyboardInteractive => Self::KeyboardInteractive,
        }
    }

    fn as_auth_method(self) -> AuthMethod {
        match self {
            Self::Password => AuthMethod::Password,
            Self::Key => AuthMethod::Key,
            Self::Agent => AuthMethod::Agent,
            Self::KeyboardInteractive => AuthMethod::KeyboardInteractive,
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
    protocol: MachineProtocol,
    original_protocol: MachineProtocol,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    totp_secret: Entity<InputState>,
    key_material: Entity<TextareaState>,
    key_certificate: Entity<TextareaState>,
    key_path: Entity<InputState>,
    proxy_jump: Entity<InputState>,
    outbound_proxy_mode: orbit_domain::SshOutboundProxyMode,
    outbound_proxy_host: Entity<InputState>,
    outbound_proxy_port: Entity<InputState>,
    outbound_proxy_username: Entity<InputState>,
    outbound_proxy_password: Entity<InputState>,
    outbound_proxy_command: Entity<InputState>,
    identity_agent: Entity<InputState>,
    forward_agent: bool,
    group: Entity<InputState>,
    remark: Entity<InputState>,
    tags: Entity<InputState>,
    keepalive_interval: Entity<InputState>,
    keepalive_count: Entity<InputState>,
    identities_only: bool,
    is_top: bool,
    auth_method: AuthMethodChoice,
    original_auth: AuthMethodChoice,
    has_credential: bool,
    has_totp_secret: bool,
    clear_totp_secret: bool,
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
            ai: AiWorkbench::preview(),
            apps: AppsWorkbench::preview(),
            notes: NotesWorkbench::preview(),
            trash: TrashWorkbench::preview(),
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
            desktop: DesktopState::preview(),
            appearance_subscription: None,
            terminal_tabs: Vec::new(),
            active_terminal: None,
            next_terminal_id: 1,
            terminal_layout: TerminalLayoutState::default(),
            terminal_triggers: TerminalTriggerWorkbench::preview(),
            file_browser: None,
            file_workspace: FileWorkspaceState::default(),
            file_tools_dialog: None,
            file_editor: None,
            hex_viewer: None,
            backup_dialog: None,
            sync_workbench: SyncWorkbench::preview(),
            remote_desktop: RemoteDesktopWorkbench::preview(),
            forward_dialog: None,
            proxy_dialog: None,
            system_action: None,
            network_config_editor: None,
            system_controls: system::SystemControls::default(),
            system_state: None,
            command_palette: None,
            shell_focus: None,
            sidebar_collapsed: false,
            intranet_dialog: None,
            snippets: demo_snippets(),
            next_snippet_id: 4,
            snippet_name_input: None,
            snippet_command_input: None,
            snippet_group_input: None,
            snippet_editing: None,
            snippet_error: None,
            host_view: HostViewMode::List,
            log_tab: None,
            system_auto_refresh: true,
            system_refresh_generation: 0,
            terminal_font_size: 12.5,
            local_terminal_profile: LocalTerminalProfile::default(),
            local_terminal_dialog: None,
            log_status: None,
            known_host_reset_confirm: None,
            settings_open: false,
            mcp_settings: McpSettingsUi::empty(),
            download_policy: DownloadRetentionUi::empty(),
            snippet_confirm_run: None,
            snippet_confirm_delete: None,
            snippet_variable_dialog: None,
            window_bounds_subscription: None,
            log_clear_confirm: None,
            log_filter_input: None,
            log_filter_subscription: None,
            system_log_filter_input: None,
            system_log_filter_subscription: None,
            system_process_filter_input: None,
            system_process_filter_subscription: None,
            snippet_search_input: None,
            snippet_search_subscription: None,
        };
        if let Ok(section) = env::var("ORBITDESK_PREVIEW_SECTION")
            && let Some(section) = preview_section(&section)
        {
            shell.model.select_section(section);
            if section == AppSection::Terminal
                && let Some(node) = shell
                    .model
                    .selected_node
                    .and_then(|index| shell.model.nodes.get_mut(index))
            {
                node.protocol = MachineProtocol::Telnet;
                node.port = MachineProtocol::Telnet.default_port();
                node.os = "Telnet 明文会话".to_owned();
            }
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
                let desktop = load_desktop_state(&runtime);
                theme::apply_settings(cx, Some(window), &desktop.appearance);
                Self {
                    model: empty_locked_model(),
                    ai: AiWorkbench::empty(false),
                    apps: AppsWorkbench::empty(false),
                    notes: NotesWorkbench::empty(false),
                    trash: TrashWorkbench::empty(false),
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
                    desktop,
                    appearance_subscription: None,
                    terminal_tabs: Vec::new(),
                    active_terminal: None,
                    next_terminal_id: 1,
                    terminal_layout: TerminalLayoutState::default(),
                    terminal_triggers: TerminalTriggerWorkbench::empty(false),
                    file_browser: None,
                    file_workspace: FileWorkspaceState::default(),
                    file_tools_dialog: None,
                    file_editor: None,
                    hex_viewer: None,
                    backup_dialog: None,
                    sync_workbench: SyncWorkbench::empty(false),
                    remote_desktop: RemoteDesktopWorkbench::empty(false),
                    forward_dialog: None,
                    proxy_dialog: None,
                    system_action: None,
                    network_config_editor: None,
                    system_controls: system::SystemControls::default(),
                    system_state: None,
                    command_palette: None,
                    shell_focus: None,
                    sidebar_collapsed: false,
                    intranet_dialog: None,
                    snippets: Vec::new(),
                    next_snippet_id: 1,
                    snippet_name_input: None,
                    snippet_command_input: None,
                    snippet_group_input: None,
                    snippet_editing: None,
                    snippet_error: None,
                    host_view: HostViewMode::List,
                    log_tab: None,
                    system_auto_refresh: false,
                    system_refresh_generation: 0,
                    terminal_font_size: 12.5,
                    local_terminal_profile: LocalTerminalProfile::default(),
                    local_terminal_dialog: None,
                    log_status: None,
                    known_host_reset_confirm: None,
                    settings_open: false,
                    mcp_settings: McpSettingsUi::empty(),
                    download_policy: DownloadRetentionUi::empty(),
                    snippet_confirm_run: None,
                    snippet_confirm_delete: None,
                    snippet_variable_dialog: None,
                    window_bounds_subscription: None,
                    log_clear_confirm: None,
                    log_filter_input: None,
                    log_filter_subscription: None,
                    system_log_filter_input: None,
                    system_log_filter_subscription: None,
                    system_process_filter_input: None,
                    system_process_filter_subscription: None,
                    snippet_search_input: None,
                    snippet_search_subscription: None,
                }
            }
            Ok(_) => {
                let desktop = load_desktop_state(&runtime);
                theme::apply_settings(cx, Some(window), &desktop.appearance);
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
                let local_terminal_profile = load_local_terminal_profile(&runtime);
                let terminal_layout = load_terminal_layout(&runtime);
                let terminal_triggers = TerminalTriggerWorkbench::from_runtime(&runtime);
                let ai = AiWorkbench::from_runtime(&runtime);
                let apps = AppsWorkbench::from_runtime(&runtime);
                let notes = NotesWorkbench::from_runtime(&runtime);
                let trash = TrashWorkbench::from_runtime(&runtime);
                let sync_workbench = SyncWorkbench::from_runtime(&runtime);
                let remote_desktop = RemoteDesktopWorkbench::from_runtime(&runtime);
                let mut shell = Self {
                    model,
                    ai,
                    apps,
                    notes,
                    trash,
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
                    desktop,
                    appearance_subscription: None,
                    terminal_tabs: Vec::new(),
                    active_terminal: None,
                    next_terminal_id: 1,
                    terminal_layout,
                    terminal_triggers,
                    file_browser: None,
                    file_workspace: FileWorkspaceState::default(),
                    file_tools_dialog: None,
                    file_editor: None,
                    hex_viewer: None,
                    backup_dialog: None,
                    sync_workbench,
                    remote_desktop,
                    forward_dialog: None,
                    proxy_dialog: None,
                    system_action: None,
                    network_config_editor: None,
                    system_controls: system::SystemControls::default(),
                    system_state: None,
                    command_palette: None,
                    shell_focus: None,
                    sidebar_collapsed,
                    intranet_dialog: None,
                    snippets,
                    next_snippet_id,
                    snippet_name_input: None,
                    snippet_command_input: None,
                    snippet_group_input: None,
                    snippet_editing: None,
                    snippet_error: None,
                    host_view: HostViewMode::List,
                    log_tab: None,
                    system_auto_refresh,
                    system_refresh_generation: 0,
                    terminal_font_size,
                    local_terminal_profile,
                    local_terminal_dialog: None,
                    log_status: None,
                    known_host_reset_confirm: None,
                    settings_open: false,
                    mcp_settings: McpSettingsUi::empty(),
                    download_policy: DownloadRetentionUi::empty(),
                    snippet_confirm_run: None,
                    snippet_confirm_delete: None,
                    snippet_variable_dialog: None,
                    window_bounds_subscription: None,
                    log_clear_confirm: None,
                    log_filter_input: None,
                    log_filter_subscription: None,
                    system_log_filter_input: None,
                    system_log_filter_subscription: None,
                    system_process_filter_input: None,
                    system_process_filter_subscription: None,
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
            ai: AiWorkbench::empty(false),
            apps: AppsWorkbench::empty(false),
            notes: NotesWorkbench::empty(false),
            trash: TrashWorkbench::empty(false),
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
            desktop: DesktopState::default(),
            appearance_subscription: None,
            terminal_tabs: Vec::new(),
            active_terminal: None,
            next_terminal_id: 1,
            terminal_layout: TerminalLayoutState::default(),
            terminal_triggers: TerminalTriggerWorkbench::empty(false),
            file_browser: None,
            file_workspace: FileWorkspaceState::default(),
            file_tools_dialog: None,
            file_editor: None,
            hex_viewer: None,
            backup_dialog: None,
            sync_workbench: SyncWorkbench::empty(false),
            remote_desktop: RemoteDesktopWorkbench::empty(false),
            forward_dialog: None,
            proxy_dialog: None,
            system_action: None,
            network_config_editor: None,
            system_controls: system::SystemControls::default(),
            system_state: None,
            command_palette: None,
            shell_focus: None,
            sidebar_collapsed: false,
            intranet_dialog: None,
            snippets: Vec::new(),
            next_snippet_id: 1,
            snippet_name_input: None,
            snippet_command_input: None,
            snippet_group_input: None,
            snippet_editing: None,
            snippet_error: None,
            host_view: HostViewMode::List,
            log_tab: None,
            system_auto_refresh: false,
            system_refresh_generation: 0,
            terminal_font_size: 12.5,
            local_terminal_profile: LocalTerminalProfile::default(),
            local_terminal_dialog: None,
            log_status: None,
            known_host_reset_confirm: None,
            settings_open: false,
            mcp_settings: McpSettingsUi::empty(),
            download_policy: DownloadRetentionUi::empty(),
            snippet_confirm_run: None,
            snippet_confirm_delete: None,
            snippet_variable_dialog: None,
            window_bounds_subscription: None,
            log_clear_confirm: None,
            log_filter_input: None,
            log_filter_subscription: None,
            system_log_filter_input: None,
            system_log_filter_subscription: None,
            system_process_filter_input: None,
            system_process_filter_subscription: None,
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
                self.ai = AiWorkbench::from_runtime(&runtime);
                self.apps = AppsWorkbench::from_runtime(&runtime);
                self.notes.reload(&runtime);
                self.trash.reload(&runtime);
                self.local_terminal_profile = load_local_terminal_profile(&runtime);
                self.terminal_triggers.reload_from_runtime(&runtime);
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
            self.file_tools_dialog = None;
            self.network_config_editor = None;
            self.system_controls = system::SystemControls::default();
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
        if self.model.active_section == AppSection::RemoteDesktop
            && section != AppSection::RemoteDesktop
        {
            self.leave_remote_desktop(window, cx);
        }
        self.model.select_section(section);
        self.record_desktop_recent(section);
        if section != AppSection::Files {
            self.file_tools_dialog = None;
        }
        if section != AppSection::System {
            self.network_config_editor = None;
            self.system_controls = system::SystemControls::default();
        }
        match section {
            AppSection::Terminal => self.open_terminal_for_selected(window, cx),
            AppSection::Files => self.open_files_for_selected(cx),
            AppSection::System => self.open_system_for_selected(cx),
            AppSection::Notes => self.refresh_notes(cx),
            AppSection::Trash => self.refresh_trash(window, cx),
            AppSection::Sync => self.refresh_sync(window, cx),
            AppSection::RemoteDesktop => self.refresh_remote_desktop(cx),
            AppSection::Apps => self.enter_apps(window, cx),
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
            AppSection::Notes => self.notes_view(cx),
            AppSection::System => self.system_view(cx),
            AppSection::Logs => self.logs_view(cx),
            AppSection::KnownHosts => self.known_hosts_view(cx),
            AppSection::Ai => self.ai_view(cx),
            AppSection::Snippets => self.snippets_view(cx),
            AppSection::Trash => self.trash_view(cx),
            AppSection::Sync => self.sync_view(cx),
            AppSection::RemoteDesktop => self.remote_desktop_view(cx),
            AppSection::Apps => self.apps_view(cx),
        }
    }
}

impl Render for OrbitShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.file_workspace
            .set_window_width(f32::from(window.bounds().size.width));
        self.observe_desktop_events();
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
                if self.appearance_subscription.is_none() {
                    self.appearance_subscription =
                        Some(window.observe_window_appearance(|window, cx| {
                            theme::sync_system_appearance(window, cx)
                        }));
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
                    let group =
                        cx.new(|cx| InputState::new(window, cx).placeholder("分组（可选）"));
                    self.snippet_name_input = Some(name);
                    self.snippet_command_input = Some(command);
                    self.snippet_group_input = Some(group);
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
                if self.system_log_filter_input.is_none() {
                    let input =
                        cx.new(|cx| InputState::new(window, cx).placeholder("过滤系统日志…"));
                    let subscription = cx.subscribe(&input, |_this, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    });
                    self.system_log_filter_input = Some(input);
                    self.system_log_filter_subscription = Some(subscription);
                }
                if self.system_process_filter_input.is_none() {
                    let input = cx.new(|cx| InputState::new(window, cx).placeholder("过滤进程名…"));
                    let subscription = cx.subscribe(&input, |_this, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    });
                    self.system_process_filter_input = Some(input);
                    self.system_process_filter_subscription = Some(subscription);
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
                self.ensure_ai_inputs(window, cx);
                self.ensure_notes_inputs(window, cx);
                self.ensure_trash_inputs(window, cx);
                self.ensure_sync_inputs(window, cx);
                self.ensure_apps_inputs(window, cx);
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
                    .on_action(cx.listener(|this, _: &OpenAppLauncher, window, cx| {
                        this.open_app_launcher(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &OpenNotificationCenter, window, cx| {
                        this.open_notification_center(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &OpenShortcutHelp, window, cx| {
                        this.open_shortcut_help_focused(window, cx);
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
                    )
                    .child(self.desktop_dock(cx));
                if let Some(palette) = self.command_palette.as_ref() {
                    root = root.child(self.command_palette_overlay(palette, cx));
                } else if let Some(launcher) = self.desktop.launcher.as_ref() {
                    root = root.child(self.app_launcher_overlay(launcher, cx));
                } else if self.desktop.apps_dialog_open {
                    root = root.child(self.desktop_apps_overlay(cx));
                } else if self.desktop.notification_center_open {
                    root = root.child(self.notification_center_overlay(cx));
                } else if self.desktop.shortcut_help_open {
                    root = root.child(self.shortcut_help_overlay(cx));
                } else if self.terminal_triggers.pending_command().is_some() {
                    root = root.child(self.terminal_trigger_command_overlay(cx));
                } else if self.terminal_triggers.dialog.is_some() {
                    root = root.child(self.terminal_triggers_dialog_overlay(cx));
                } else if self.terminal_layout.replay.is_some() {
                    root = root.child(self.terminal_replay_overlay(cx));
                } else if let Some(dialog) = self.intranet_dialog.as_ref() {
                    root = root.child(self.intranet_dialog_overlay(dialog, cx));
                } else if let Some(dialog) = self.snippet_variable_dialog.as_ref() {
                    root = root.child(self.snippet_variable_dialog_overlay(dialog, cx));
                } else if let Some(dialog) = self.backup_dialog.as_ref() {
                    root = root.child(self.backup_dialog_overlay(dialog, window, cx));
                } else if let Some(editor) = self.sync_workbench.editor.as_ref() {
                    root = root.child(self.sync_target_editor_overlay(editor, cx));
                } else if let Some(editor) = self.remote_desktop.editor.as_ref() {
                    root = root.child(self.remote_desktop_editor_overlay(editor, cx));
                } else if let Some(dialog) = self.forward_dialog.as_ref() {
                    root = root.child(self.forward_dialog_overlay(dialog, cx));
                } else if let Some(dialog) = self.proxy_dialog.as_ref() {
                    root = root.child(self.proxy_dialog_overlay(dialog, cx));
                } else if let Some(confirm) = self.system_action.as_ref() {
                    root = root.child(self.system_action_overlay(confirm, cx));
                } else if let Some(editor) = self.network_config_editor.as_ref() {
                    root = root.child(self.network_config_editor_overlay(editor, cx));
                } else if self.system_controls.mount_editor.is_some()
                    || self.system_controls.timezone_editor.is_some()
                {
                    root = root.child(self.system_controls_overlay(cx));
                } else if let Some(editor) = self.node_editor.as_ref() {
                    root = root.child(self.node_editor_overlay(editor, cx));
                } else if let Some(confirm) = self.delete_confirm.as_ref() {
                    root = root.child(self.delete_confirm_overlay(confirm, cx));
                } else if let Some(dialog) = self.local_terminal_dialog.as_ref() {
                    root = root.child(self.local_terminal_settings_overlay(dialog, cx));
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
                shell.update(cx, |shell, cx| {
                    shell.apply_loaded_desktop_appearance(window, cx);
                });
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
                let preview_terminal = env::var("ORBITDESK_PREVIEW_TERMINAL")
                    .ok()
                    .and_then(|value| preview_terminal_mode(&value))
                    .or_else(|| {
                        env::var("ORBITDESK_PREVIEW_LOCAL_TERMINAL")
                            .ok()
                            .filter(|value| value == "1")
                            .map(|_| PreviewTerminalMode::Local)
                    });
                match preview_terminal {
                    Some(PreviewTerminalMode::Ssh) => {
                        shell.update(cx, |shell, cx| {
                            if shell.model.selected().is_some() {
                                shell.model.select_section(AppSection::Terminal);
                                shell.open_terminal_for_selected(window, cx);
                            }
                        });
                    }
                    Some(PreviewTerminalMode::Local) => {
                        shell.update(cx, |shell, cx| {
                            shell.model.select_section(AppSection::Terminal);
                            shell.open_local_terminal(window, cx);
                        });
                    }
                    None => {}
                }
                if env::var("ORBITDESK_PREVIEW_PALETTE").is_ok_and(|value| value == "1") {
                    shell.update(cx, |shell, cx| {
                        shell.open_command_palette(window, cx);
                    });
                }
                if env::var("ORBITDESK_PREVIEW_REMOTE_DESKTOP")
                    .is_ok_and(|value| value == "connect")
                {
                    shell.update(cx, |shell, cx| {
                        if shell.model.active_section == AppSection::RemoteDesktop
                            && let Some(target_id) =
                                shell.remote_desktop.selected_target_id.clone().or_else(|| {
                                    shell
                                        .remote_desktop
                                        .targets
                                        .first()
                                        .map(|target| target.id.clone())
                                })
                        {
                            shell.connect_remote_desktop(target_id, window, cx);
                        }
                    });
                }
                shell
            })
            .detach_and_log_err(cx);
        });
}

pub fn run_mcp_stdio(data_dir: Option<PathBuf>) -> Result<(), String> {
    let directory = data_dir.or_else(native_data_dir).ok_or_else(|| {
        "未找到工作区数据目录；请使用 --data-dir <目录> 或设置 ORBITDESK_NATIVE_DATA_DIR".to_owned()
    })?;
    let runtime = NativeRuntime::open(RuntimePaths::for_data_dir(directory))
        .map_err(|error| error.to_string())?;
    runtime
        .run_mcp_stdio_blocking()
        .map_err(|error| error.to_string())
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
        "notes" => Some(AppSection::Notes),
        "trash" => Some(AppSection::Trash),
        "sync" => Some(AppSection::Sync),
        "remote-desktop" => Some(AppSection::RemoteDesktop),
        "apps" => Some(AppSection::Apps),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewTerminalMode {
    Ssh,
    Local,
}

fn preview_terminal_mode(value: &str) -> Option<PreviewTerminalMode> {
    match value {
        "start" | "ssh" => Some(PreviewTerminalMode::Ssh),
        "local" | "local-start" => Some(PreviewTerminalMode::Local),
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

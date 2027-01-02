//! 原生 VNC 远程桌面：目标管理、帧缓冲、输入映射与剪贴板。

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use orbit_domain::SecretString;
use orbit_runtime::{
    RemoteDesktopTargetConfig, RemoteDesktopTestResult, VncDesktopSnapshot, VncDesktopState,
    VncFrameBuffer, VncModifiers, VncPointerEvent, keysym_for_char, keysym_for_key,
};

use super::*;

const PREVIEW_FRAME_WIDTH: u16 = 960;
const PREVIEW_FRAME_HEIGHT: u16 = 540;
const MAX_SEND_CLIPBOARD_CHARS: usize = 4096;
const MAX_IMAGE_EDGE: u16 = 1280;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RemoteDesktopPhase {
    Idle,
    Connecting,
    Connected,
    Reconnecting(u32),
    Disconnected,
    Failed(String),
    Closed,
}

impl RemoteDesktopPhase {
    fn label(&self) -> String {
        match self {
            Self::Idle => "未连接".to_owned(),
            Self::Connecting => "正在连接…".to_owned(),
            Self::Connected => "已连接".to_owned(),
            Self::Reconnecting(attempt) => format!("正在重连（第 {attempt} 次）…"),
            Self::Disconnected => "已断开".to_owned(),
            Self::Failed(message) => format!("连接失败：{message}"),
            Self::Closed => "会话已关闭".to_owned(),
        }
    }

    fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }

    fn is_active_transport(&self) -> bool {
        matches!(
            self,
            Self::Connecting | Self::Connected | Self::Reconnecting(_)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RemoteDesktopTestState {
    Testing,
    Success(String),
    Failed(String),
}

#[derive(Clone)]
pub(super) struct PreviewFrame {
    width: u16,
    height: u16,
    rgba: Vec<u8>,
}

#[derive(Clone)]
pub(super) enum RemoteDesktopFrame {
    Native(Arc<VncFrameBuffer>),
    Preview(Arc<PreviewFrame>),
}

impl RemoteDesktopFrame {
    pub(super) fn dimensions(&self) -> (u16, u16) {
        match self {
            Self::Native(buffer) => (buffer.width(), buffer.height()),
            Self::Preview(frame) => (frame.width, frame.height),
        }
    }

    pub(super) fn rgba(&self) -> &[u8] {
        match self {
            Self::Native(buffer) => buffer.rgba(),
            Self::Preview(frame) => &frame.rgba,
        }
    }
}

pub(super) struct RemoteDesktopEditor {
    pub(super) existing: Option<RemoteDesktopTargetConfig>,
    pub(super) name: Entity<InputState>,
    pub(super) host: Entity<InputState>,
    pub(super) port: Entity<InputState>,
    pub(super) password: Entity<InputState>,
    pub(super) ssh_node: Entity<InputState>,
    pub(super) scale_percent: Entity<InputState>,
    pub(super) clear_password: bool,
    pub(super) read_only: bool,
    pub(super) fit_to_window: bool,
    pub(super) error: Option<String>,
}

impl std::fmt::Debug for RemoteDesktopEditor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteDesktopEditor")
            .field(
                "existing_id",
                &self.existing.as_ref().map(|target| &target.id),
            )
            .field("clear_password", &self.clear_password)
            .field("read_only", &self.read_only)
            .field("fit_to_window", &self.fit_to_window)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

pub(super) struct RemoteDesktopWorkbench {
    pub(super) preview: bool,
    pub(super) targets: Vec<RemoteDesktopTargetConfig>,
    pub(super) selected_target_id: Option<String>,
    pub(super) active_target: Option<RemoteDesktopTargetConfig>,
    pub(super) session_active: bool,
    pub(super) phase: RemoteDesktopPhase,
    pub(super) server_name: Option<String>,
    pub(super) frame: Option<RemoteDesktopFrame>,
    pub(super) frame_png: Option<Vec<u8>>,
    pub(super) frame_image: Option<Arc<Image>>,
    pub(super) frame_revision: u64,
    pub(super) last_snapshot_revision: Option<u64>,
    pub(super) frame_size: Option<(u16, u16)>,
    pub(super) update_count: u64,
    pub(super) last_update_rectangles: usize,
    pub(super) reconnect_count: u32,
    pub(super) full_update_requests: u64,
    pub(super) incremental_update_requests: u64,
    pub(super) cut_text: Option<String>,
    pub(super) cut_text_revision: u64,
    pub(super) received_cut_revision: u64,
    pub(super) clipboard_received_count: u64,
    pub(super) sent_clipboard_chars: usize,
    pub(super) pointer_x: u16,
    pub(super) pointer_y: u16,
    pub(super) pointer_buttons: u8,
    pub(super) modifiers: VncModifiers,
    pub(super) pointer_events: u64,
    pub(super) key_events: u64,
    pub(super) wheel_events: u64,
    pub(super) blocked_inputs: u64,
    pub(super) last_input: Option<String>,
    pub(super) error: Option<String>,
    pub(super) notice: Option<String>,
    pub(super) editor: Option<RemoteDesktopEditor>,
    pub(super) delete_confirm: Option<String>,
    pub(super) test_states: HashMap<String, RemoteDesktopTestState>,
    pub(super) busy_target_id: Option<String>,
    pub(super) clipboard_busy: bool,
    pub(super) focus: Option<FocusHandle>,
    pub(super) bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(super) event_generation: u64,
    pub(super) fullscreen: bool,
}

impl std::fmt::Debug for RemoteDesktopWorkbench {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteDesktopWorkbench")
            .field("preview", &self.preview)
            .field("targets", &self.targets)
            .field("selected_target_id", &self.selected_target_id)
            .field(
                "active_target_id",
                &self.active_target.as_ref().map(|target| &target.id),
            )
            .field("session_active", &self.session_active)
            .field("phase", &self.phase)
            .field("frame_size", &self.frame_size)
            .field("update_count", &self.update_count)
            .field("reconnect_count", &self.reconnect_count)
            .field("pointer_events", &self.pointer_events)
            .field("key_events", &self.key_events)
            .field("wheel_events", &self.wheel_events)
            .finish_non_exhaustive()
    }
}

impl RemoteDesktopWorkbench {
    pub(super) fn empty(preview: bool) -> Self {
        Self {
            preview,
            targets: Vec::new(),
            selected_target_id: None,
            active_target: None,
            session_active: false,
            phase: RemoteDesktopPhase::Idle,
            server_name: None,
            frame: None,
            frame_png: None,
            frame_image: None,
            frame_revision: 0,
            last_snapshot_revision: None,
            frame_size: None,
            update_count: 0,
            last_update_rectangles: 0,
            reconnect_count: 0,
            full_update_requests: 0,
            incremental_update_requests: 0,
            cut_text: None,
            cut_text_revision: 0,
            received_cut_revision: 0,
            clipboard_received_count: 0,
            sent_clipboard_chars: 0,
            pointer_x: 0,
            pointer_y: 0,
            pointer_buttons: 0,
            modifiers: VncModifiers::NONE,
            pointer_events: 0,
            key_events: 0,
            wheel_events: 0,
            blocked_inputs: 0,
            last_input: None,
            error: None,
            notice: None,
            editor: None,
            delete_confirm: None,
            test_states: HashMap::new(),
            busy_target_id: None,
            clipboard_busy: false,
            focus: None,
            bounds: Rc::new(Cell::new(None)),
            event_generation: 0,
            fullscreen: false,
        }
    }

    pub(super) fn preview() -> Self {
        let mut workbench = Self::empty(true);
        workbench.targets = vec![
            RemoteDesktopTargetConfig {
                id: "desktop-preview-linux".to_owned(),
                name: "设计工作站 · Linux".to_owned(),
                host: "10.0.24.18".to_owned(),
                port: 5901,
                password: Some("preview-desktop-password".to_owned()),
                ssh_node_id: Some("edge-gateway-01".to_owned()),
                read_only: false,
                fit_to_window: true,
                scale_percent: 100,
            },
            RemoteDesktopTargetConfig {
                id: "desktop-preview-lab".to_owned(),
                name: "实验室 Windows".to_owned(),
                host: "10.0.36.12".to_owned(),
                port: 5900,
                password: None,
                ssh_node_id: None,
                read_only: true,
                fit_to_window: false,
                scale_percent: 90,
            },
        ];
        workbench.selected_target_id = workbench.targets.first().map(|target| target.id.clone());
        workbench
    }

    pub(super) fn from_runtime(runtime: &NativeRuntime) -> Self {
        let mut workbench = Self::empty(false);
        match runtime.list_remote_desktop_targets_blocking() {
            Ok(targets) => {
                workbench.selected_target_id = targets.first().map(|target| target.id.clone());
                workbench.targets = targets;
            }
            Err(error) => {
                workbench.error = Some(format!("读取远程桌面目标失败 ({}): {error}", error.code()));
            }
        }
        workbench
    }

    fn reset_session_state(&mut self) {
        self.active_target = None;
        self.session_active = false;
        self.phase = RemoteDesktopPhase::Idle;
        self.server_name = None;
        self.frame = None;
        self.frame_png = None;
        self.frame_image = None;
        self.frame_revision = 0;
        self.last_snapshot_revision = None;
        self.frame_size = None;
        self.update_count = 0;
        self.last_update_rectangles = 0;
        self.reconnect_count = 0;
        self.full_update_requests = 0;
        self.incremental_update_requests = 0;
        self.cut_text = None;
        self.cut_text_revision = 0;
        self.received_cut_revision = 0;
        self.pointer_x = 0;
        self.pointer_y = 0;
        self.pointer_buttons = 0;
        self.modifiers = VncModifiers::NONE;
        self.last_input = None;
        self.clipboard_busy = false;
    }

    fn set_frame(&mut self, frame: RemoteDesktopFrame) {
        let (width, height) = frame.dimensions();
        self.frame_size = Some((width, height));
        let encoded = encode_rgba_png(width, height, frame.rgba());
        self.frame = Some(frame);
        match encoded {
            Ok(bytes) => {
                self.frame_image =
                    Some(Arc::new(Image::from_bytes(ImageFormat::Png, bytes.clone())));
                self.frame_png = Some(bytes);
            }
            Err(error) => {
                self.frame_image = None;
                self.frame_png = None;
                self.error = Some(format!("远程桌面帧编码失败: {error}"));
            }
        }
    }
}

impl OrbitShell {
    pub(super) fn refresh_remote_desktop(&mut self, cx: &mut Context<Self>) {
        if let Some(runtime) = self.open_runtime() {
            self.remote_desktop.error = None;
            match runtime.list_remote_desktop_targets_blocking() {
                Ok(targets) => {
                    self.remote_desktop.targets = targets;
                    let selected_exists = self
                        .remote_desktop
                        .selected_target_id
                        .as_deref()
                        .is_some_and(|id| {
                            self.remote_desktop
                                .targets
                                .iter()
                                .any(|target| target.id == id)
                        });
                    if !selected_exists {
                        self.remote_desktop.selected_target_id = self
                            .remote_desktop
                            .targets
                            .first()
                            .map(|target| target.id.clone());
                    }
                }
                Err(error) => {
                    self.remote_desktop.error =
                        Some(format!("读取远程桌面目标失败 ({}): {error}", error.code()));
                }
            }
            if let Some(active_id) = self
                .remote_desktop
                .active_target
                .as_ref()
                .map(|target| target.id.clone())
                && !runtime.has_remote_desktop_session_blocking(&active_id)
            {
                self.remote_desktop.event_generation =
                    self.remote_desktop.event_generation.saturating_add(1);
                self.remote_desktop.reset_session_state();
            }
            self.remote_desktop.preview = false;
        }
        cx.notify();
    }

    pub(super) fn leave_remote_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_remote_desktop_session(window, cx);
    }

    pub(super) fn close_remote_desktop_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote_desktop.fullscreen {
            window.toggle_fullscreen();
            self.remote_desktop.fullscreen = false;
        }
        self.remote_desktop.event_generation =
            self.remote_desktop.event_generation.saturating_add(1);
        if let Some(target) = self.remote_desktop.active_target.clone()
            && (!self.remote_desktop.preview || self.remote_desktop.session_active)
            && let Some(runtime) = self.open_runtime()
        {
            let _ = runtime.close_remote_desktop_blocking(&target.id);
        }
        self.remote_desktop.reset_session_state();
        self.remote_desktop.error = None;
        self.remote_desktop.notice = Some("远程桌面会话已关闭".to_owned());
        cx.notify();
    }

    pub(super) fn open_remote_desktop_editor(
        &mut self,
        existing: Option<&RemoteDesktopTargetConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("例如：设计工作站 · 5901"));
        let host =
            cx.new(|cx| InputState::new(window, cx).placeholder("主机名或 IP，例如 10.0.24.18"));
        let port = cx.new(|cx| InputState::new(window, cx).placeholder("5900"));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("VNC 口令（可选）")
        });
        let ssh_node = cx
            .new(|cx| InputState::new(window, cx).placeholder("可选：SSH 隧道节点 ID，留空为直连"));
        let scale_percent = cx.new(|cx| InputState::new(window, cx).placeholder("25–400"));
        name.update(cx, |state, cx| {
            state.set_value(
                existing
                    .map(|target| target.name.clone())
                    .unwrap_or_default(),
                window,
                cx,
            );
        });
        host.update(cx, |state, cx| {
            state.set_value(
                existing
                    .map(|target| target.host.clone())
                    .unwrap_or_default(),
                window,
                cx,
            );
        });
        port.update(cx, |state, cx| {
            state.set_value(
                existing
                    .map(|target| target.port.to_string())
                    .unwrap_or_else(|| "5900".to_owned()),
                window,
                cx,
            );
        });
        ssh_node.update(cx, |state, cx| {
            state.set_value(
                existing
                    .and_then(|target| target.ssh_node_id.clone())
                    .unwrap_or_default(),
                window,
                cx,
            );
        });
        scale_percent.update(cx, |state, cx| {
            state.set_value(
                existing
                    .map(|target| target.scale_percent.to_string())
                    .unwrap_or_else(|| "100".to_owned()),
                window,
                cx,
            );
        });
        if existing
            .and_then(|target| target.password.as_ref())
            .is_some()
        {
            password.update(cx, |state, cx| {
                state.set_placeholder("留空保留当前 VNC 口令", window, cx);
            });
        }
        name.update(cx, |state, cx| state.focus(window, cx));
        self.command_palette = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.forward_dialog = None;
        self.remote_desktop.editor = Some(RemoteDesktopEditor {
            existing: existing.cloned(),
            name,
            host,
            port,
            password,
            ssh_node,
            scale_percent,
            clear_password: false,
            read_only: existing.is_some_and(|target| target.read_only),
            fit_to_window: existing.is_none_or(|target| target.fit_to_window),
            error: None,
        });
        cx.notify();
    }

    pub(super) fn close_remote_desktop_editor(&mut self, cx: &mut Context<Self>) {
        self.remote_desktop.editor = None;
        cx.notify();
    }

    pub(super) fn toggle_remote_desktop_editor_flag(
        &mut self,
        flag: RemoteDesktopFlag,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.remote_desktop.editor.as_mut() {
            match flag {
                RemoteDesktopFlag::ReadOnly => editor.read_only = !editor.read_only,
                RemoteDesktopFlag::Fit => editor.fit_to_window = !editor.fit_to_window,
                RemoteDesktopFlag::ClearPassword => {
                    editor.clear_password = !editor.clear_password;
                }
            }
            editor.error = None;
        }
        cx.notify();
    }

    pub(super) fn set_remote_desktop_editor_ssh_node(
        &mut self,
        node_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.remote_desktop.editor.as_mut() {
            editor.ssh_node.update(cx, |state, cx| {
                state.set_value(node_id.clone().unwrap_or_default(), window, cx);
            });
            editor.error = None;
        }
        cx.notify();
    }

    pub(super) fn submit_remote_desktop_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.remote_desktop.editor.as_ref() else {
            return;
        };
        let config = match remote_desktop_target_from_editor(editor, cx) {
            Ok(config) => config,
            Err(error) => {
                self.set_remote_desktop_editor_error(error, cx);
                return;
            }
        };
        let is_edit = editor.existing.is_some();
        if self.remote_desktop.preview {
            let mut saved = config;
            if saved.id.trim().is_empty() {
                saved.id = unique_preview_desktop_id(&self.remote_desktop.targets);
            }
            if let Some(existing) = self
                .remote_desktop
                .targets
                .iter_mut()
                .find(|target| target.id == saved.id)
            {
                *existing = saved.clone();
            } else {
                self.remote_desktop.targets.push(saved.clone());
            }
            if self
                .remote_desktop
                .active_target
                .as_ref()
                .is_some_and(|target| target.id == saved.id)
            {
                self.remote_desktop.active_target = Some(saved.clone());
            }
            self.remote_desktop.selected_target_id = Some(saved.id.clone());
            self.remote_desktop.editor = None;
            self.remote_desktop.error = None;
            let message = format!(
                "预览模式：{}远程桌面目标 {}（仅内存）",
                if is_edit { "已保存" } else { "已创建" },
                saved.name
            );
            self.remote_desktop.notice = Some(message.clone());
            self.model.activity = message;
        } else if let Some(runtime) = self.open_runtime() {
            let active_id = self
                .remote_desktop
                .active_target
                .as_ref()
                .map(|target| target.id.clone());
            let saved_id = config.id.clone();
            let saved_name = config.name.clone();
            let saved_host = config.host.clone();
            match runtime.save_remote_desktop_target_blocking(config) {
                Ok(targets) => {
                    self.remote_desktop.targets = targets;
                    let saved = self
                        .remote_desktop
                        .targets
                        .iter()
                        .rev()
                        .find(|target| {
                            if saved_id.is_empty() {
                                target.name == saved_name && target.host == saved_host
                            } else {
                                target.id == saved_id
                            }
                        })
                        .cloned();
                    if let Some(saved) = saved {
                        self.remote_desktop.selected_target_id = Some(saved.id.clone());
                        if active_id.as_deref() == Some(saved.id.as_str()) {
                            let _ = runtime
                                .set_remote_desktop_read_only_blocking(&saved.id, saved.read_only);
                            self.remote_desktop.active_target = Some(saved.clone());
                        }
                        let message = format!(
                            "{}远程桌面目标 {}",
                            if is_edit { "已保存" } else { "已创建" },
                            saved.name
                        );
                        self.remote_desktop.notice = Some(message.clone());
                        self.model.activity = message;
                    }
                    self.remote_desktop.editor = None;
                    self.remote_desktop.error = None;
                }
                Err(error) => {
                    self.set_remote_desktop_editor_error(
                        format!("保存远程桌面目标失败 ({}): {error}", error.code()),
                        cx,
                    );
                    return;
                }
            }
        } else {
            self.set_remote_desktop_editor_error(
                "当前工作区不可写；请先解锁真实工作区后再保存远程桌面目标。".to_owned(),
                cx,
            );
            return;
        }
        cx.notify();
    }

    fn set_remote_desktop_editor_error(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(editor) = self.remote_desktop.editor.as_mut() {
            editor.error = Some(error);
        }
        cx.notify();
    }

    pub(super) fn select_remote_desktop_target(
        &mut self,
        target_id: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .remote_desktop
            .targets
            .iter()
            .any(|target| target.id == target_id)
        {
            self.remote_desktop.selected_target_id = Some(target_id);
            cx.notify();
        }
    }

    pub(super) fn request_delete_remote_desktop_target(
        &mut self,
        target_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.remote_desktop.busy_target_id.is_some()
            || (self
                .remote_desktop
                .active_target
                .as_ref()
                .is_some_and(|target| target.id == target_id)
                && self.remote_desktop.phase.is_active_transport())
        {
            return;
        }
        self.remote_desktop.delete_confirm = Some(target_id);
        cx.notify();
    }

    pub(super) fn cancel_delete_remote_desktop_target(&mut self, cx: &mut Context<Self>) {
        self.remote_desktop.delete_confirm = None;
        cx.notify();
    }

    pub(super) fn confirm_delete_remote_desktop_target(
        &mut self,
        target_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .remote_desktop
            .targets
            .iter()
            .find(|target| target.id == target_id)
            .map(|target| target.name.clone())
        else {
            self.remote_desktop.delete_confirm = None;
            cx.notify();
            return;
        };
        if self
            .remote_desktop
            .active_target
            .as_ref()
            .is_some_and(|target| target.id == target_id)
        {
            self.close_remote_desktop_session(window, cx);
        }
        if self.remote_desktop.preview {
            self.remote_desktop
                .targets
                .retain(|target| target.id != target_id);
            self.remote_desktop.test_states.remove(&target_id);
            self.remote_desktop.delete_confirm = None;
            if self.remote_desktop.selected_target_id.as_deref() == Some(target_id.as_str()) {
                self.remote_desktop.selected_target_id = self
                    .remote_desktop
                    .targets
                    .first()
                    .map(|target| target.id.clone());
            }
            self.remote_desktop.error = None;
            let message = format!("预览模式：已删除远程桌面目标 {name}");
            self.remote_desktop.notice = Some(message.clone());
            self.model.activity = message;
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.delete_remote_desktop_target_blocking(&target_id) {
                Ok(targets) => {
                    self.remote_desktop.targets = targets;
                    self.remote_desktop.test_states.remove(&target_id);
                    self.remote_desktop.delete_confirm = None;
                    if self.remote_desktop.selected_target_id.as_deref() == Some(target_id.as_str())
                    {
                        self.remote_desktop.selected_target_id = self
                            .remote_desktop
                            .targets
                            .first()
                            .map(|target| target.id.clone());
                    }
                    self.remote_desktop.error = None;
                    let message = format!("已删除远程桌面目标 {name}");
                    self.remote_desktop.notice = Some(message.clone());
                    self.model.activity = message;
                }
                Err(error) => {
                    self.remote_desktop.delete_confirm = None;
                    self.remote_desktop.error =
                        Some(format!("删除远程桌面目标失败 ({}): {error}", error.code()));
                    self.remote_desktop.notice = None;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn test_remote_desktop_target(&mut self, target_id: String, cx: &mut Context<Self>) {
        if self.remote_desktop.busy_target_id.is_some() {
            return;
        }
        let Some(target) = self
            .remote_desktop
            .targets
            .iter()
            .find(|target| target.id == target_id)
            .cloned()
        else {
            return;
        };
        if let Some(node) = self.model.selected()
            && !node.supports_ssh_features()
        {
            let message = format!(
                "{} 使用 {}，不支持远程桌面；该功能仅适用于 SSH 节点",
                node.name,
                node.protocol.label()
            );
            self.remote_desktop.error = Some(message.clone());
            self.model.activity = message;
            cx.notify();
            return;
        }
        if let Some(tunnel_node) = target.ssh_node_id.as_deref().and_then(|id| {
            self.model
                .nodes
                .iter()
                .find(|node| node.id == id)
                .filter(|node| !node.supports_ssh_features())
        }) {
            let message = format!(
                "远程桌面隧道节点 {} 使用 {}，无法建立 SSH 隧道",
                tunnel_node.name,
                tunnel_node.protocol.label()
            );
            self.remote_desktop.error = Some(message.clone());
            self.model.activity = message;
            cx.notify();
            return;
        }
        self.remote_desktop.selected_target_id = Some(target_id.clone());
        if self.remote_desktop.preview {
            let message = format!(
                "连接测试通过 · 预览模拟 · {}:{} · 1440×900",
                target.host, target.port
            );
            self.remote_desktop
                .test_states
                .insert(target_id, RemoteDesktopTestState::Success(message.clone()));
            self.remote_desktop.error = None;
            self.remote_desktop.notice = Some(message.clone());
            self.model.activity = message;
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.remote_desktop.error = Some("只有已解锁的本地工作区可以测试远端桌面".to_owned());
            cx.notify();
            return;
        };
        self.remote_desktop.busy_target_id = Some(target_id.clone());
        self.remote_desktop
            .test_states
            .insert(target_id.clone(), RemoteDesktopTestState::Testing);
        self.remote_desktop.error = None;
        self.remote_desktop.notice = None;
        self.model.activity = format!("正在测试远程桌面 {}…", target.name);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.test_remote_desktop_target_blocking(&target) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_remote_desktop_test(target_id, result, cx);
            });
        })
        .detach();
    }

    fn finish_remote_desktop_test(
        &mut self,
        target_id: String,
        result: Result<RemoteDesktopTestResult, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        if self.remote_desktop.busy_target_id.as_deref() != Some(target_id.as_str()) {
            return;
        }
        self.remote_desktop.busy_target_id = None;
        match result {
            Ok(test) => {
                let message = if test.server_name.trim().is_empty() {
                    format!(
                        "连接测试通过 · {}×{} · RFB {}.{}",
                        test.width,
                        test.height,
                        test.negotiated_version.0,
                        test.negotiated_version.1
                    )
                } else {
                    format!(
                        "连接测试通过 · {} · {}×{} · RFB {}.{}",
                        test.server_name,
                        test.width,
                        test.height,
                        test.negotiated_version.0,
                        test.negotiated_version.1
                    )
                };
                self.remote_desktop
                    .test_states
                    .insert(target_id, RemoteDesktopTestState::Success(message.clone()));
                self.remote_desktop.error = None;
                self.remote_desktop.notice = Some(message.clone());
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("远程桌面连接测试失败 ({}): {error}", error.code());
                self.remote_desktop
                    .test_states
                    .insert(target_id, RemoteDesktopTestState::Failed(message.clone()));
                self.remote_desktop.error = Some(message.clone());
                self.remote_desktop.notice = None;
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    pub(super) fn connect_remote_desktop(
        &mut self,
        target_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote_desktop.busy_target_id.is_some() {
            return;
        }
        let Some(target) = self
            .remote_desktop
            .targets
            .iter()
            .find(|target| target.id == target_id)
            .cloned()
        else {
            return;
        };
        let previous_id = self
            .remote_desktop
            .active_target
            .as_ref()
            .map(|target| target.id.clone());
        if previous_id.is_some() {
            self.remote_desktop.event_generation =
                self.remote_desktop.event_generation.saturating_add(1);
            if !self.remote_desktop.preview
                && let Some(previous_id) = previous_id
                && let Some(runtime) = self.open_runtime()
            {
                let _ = runtime.close_remote_desktop_blocking(&previous_id);
            }
            self.remote_desktop.reset_session_state();
        }
        self.remote_desktop.selected_target_id = Some(target.id.clone());
        self.remote_desktop.active_target = Some(target.clone());
        self.remote_desktop.error = None;
        self.remote_desktop.delete_confirm = None;
        let focus = match self.remote_desktop.focus.clone() {
            Some(focus) => focus,
            None => {
                let focus = cx.focus_handle();
                self.remote_desktop.focus = Some(focus.clone());
                focus
            }
        };
        window.focus(&focus, cx);
        self.remote_desktop.event_generation =
            self.remote_desktop.event_generation.saturating_add(1);
        let generation = self.remote_desktop.event_generation;
        if self.remote_desktop.preview {
            self.start_preview_remote_desktop(&target, cx);
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.remote_desktop.phase = RemoteDesktopPhase::Failed("当前工作区不可用".to_owned());
            self.remote_desktop.error = Some("只有已解锁的本地工作区可以连接远程桌面".to_owned());
            cx.notify();
            return;
        };
        self.remote_desktop.phase = RemoteDesktopPhase::Connecting;
        self.remote_desktop.session_active = false;
        self.remote_desktop.busy_target_id = Some(target.id.clone());
        self.remote_desktop.notice = Some(format!("正在连接 {}…", target.name));
        self.model.activity = format!("正在连接远程桌面 {}…", target.name);
        cx.notify();
        let task_target = target.id.clone();
        let task_runtime = runtime.clone();
        let task = cx
            .background_executor()
            .spawn(async move { task_runtime.open_remote_desktop_blocking(&task_target) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_open_remote_desktop(
                    target.id.clone(),
                    generation,
                    result,
                    &runtime,
                    cx,
                );
            });
        })
        .detach();
    }

    fn start_preview_remote_desktop(
        &mut self,
        target: &RemoteDesktopTargetConfig,
        cx: &mut Context<Self>,
    ) {
        self.remote_desktop.session_active = true;
        self.remote_desktop.phase = RemoteDesktopPhase::Connected;
        self.remote_desktop.server_name = Some("OrbitDesk Preview Desktop".to_owned());
        self.remote_desktop.update_count = 1;
        self.remote_desktop.last_update_rectangles = 12;
        self.remote_desktop.full_update_requests = 1;
        self.remote_desktop.reconnect_count = 0;
        self.remote_desktop.pointer_buttons = 0;
        self.remote_desktop.modifiers = VncModifiers::NONE;
        self.remote_desktop.error = None;
        self.remote_desktop.frame_revision = 1;
        let frame = RemoteDesktopFrame::Preview(Arc::new(preview_desktop_frame()));
        self.remote_desktop.set_frame(frame);
        self.remote_desktop.cut_text = Some("OrbitDesk 预览远端剪贴板".to_owned());
        self.remote_desktop.cut_text_revision = 1;
        self.remote_desktop.received_cut_revision = 1;
        self.remote_desktop.clipboard_received_count = 1;
        if let Some(text) = self.remote_desktop.cut_text.clone() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        let message = format!(
            "预览模式：已连接到 {} · {}×{} · 当前为模拟画面",
            target.name, PREVIEW_FRAME_WIDTH, PREVIEW_FRAME_HEIGHT
        );
        self.remote_desktop.notice = Some(message.clone());
        self.model.activity = message;
    }

    fn finish_open_remote_desktop(
        &mut self,
        target_id: String,
        generation: u64,
        result: Result<VncDesktopSnapshot, RuntimeError>,
        runtime: &NativeRuntime,
        cx: &mut Context<Self>,
    ) {
        if generation != self.remote_desktop.event_generation {
            let _ = runtime.close_remote_desktop_blocking(&target_id);
            return;
        }
        if self.remote_desktop.busy_target_id.as_deref() == Some(target_id.as_str()) {
            self.remote_desktop.busy_target_id = None;
        }
        match result {
            Ok(snapshot) => {
                self.remote_desktop.session_active = true;
                self.receive_remote_snapshot(&target_id, generation, snapshot, cx);
                self.spawn_remote_desktop_event_loop(target_id, generation, runtime.clone(), cx);
            }
            Err(error) => {
                let message = format!("连接远程桌面失败 ({}): {error}", error.code());
                self.remote_desktop.session_active = false;
                self.remote_desktop.phase = RemoteDesktopPhase::Failed(message.clone());
                self.remote_desktop.error = Some(message.clone());
                self.remote_desktop.notice = None;
                self.model.activity = message;
                cx.notify();
            }
        }
        cx.notify();
    }

    fn spawn_remote_desktop_event_loop(
        &mut self,
        target_id: String,
        generation: u64,
        runtime: NativeRuntime,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let snapshot = runtime.remote_desktop_snapshot_blocking(&target_id);
                let terminal = snapshot
                    .as_ref()
                    .is_ok_and(|snapshot| matches!(snapshot.state, VncDesktopState::Closed));
                let keep = this
                    .update(cx, |shell, cx| {
                        if generation != shell.remote_desktop.event_generation
                            || shell
                                .remote_desktop
                                .active_target
                                .as_ref()
                                .is_none_or(|target| target.id != target_id)
                        {
                            return false;
                        }
                        match snapshot {
                            Ok(snapshot) => {
                                shell.receive_remote_snapshot(&target_id, generation, snapshot, cx);
                            }
                            Err(_) => return false,
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep || terminal {
                    break;
                }
            }
        })
        .detach();
    }

    fn receive_remote_snapshot(
        &mut self,
        target_id: &str,
        generation: u64,
        snapshot: VncDesktopSnapshot,
        cx: &mut Context<Self>,
    ) {
        if generation != self.remote_desktop.event_generation
            || self
                .remote_desktop
                .active_target
                .as_ref()
                .is_none_or(|target| target.id != target_id)
        {
            return;
        }
        if self.remote_desktop.last_snapshot_revision == Some(snapshot.revision) {
            return;
        }
        self.remote_desktop.last_snapshot_revision = Some(snapshot.revision);
        let previous_phase = self.remote_desktop.phase.clone();
        self.remote_desktop.phase = match &snapshot.state {
            VncDesktopState::Connecting => RemoteDesktopPhase::Connecting,
            VncDesktopState::Connected => RemoteDesktopPhase::Connected,
            VncDesktopState::Reconnecting { attempt } => RemoteDesktopPhase::Reconnecting(*attempt),
            VncDesktopState::Disconnected => RemoteDesktopPhase::Disconnected,
            VncDesktopState::Failed { message } => {
                RemoteDesktopPhase::Failed(normalize_remote_desktop_error(message))
            }
            VncDesktopState::Closed => RemoteDesktopPhase::Closed,
        };
        self.remote_desktop.server_name = snapshot
            .server_info
            .as_ref()
            .map(|info| info.name.clone())
            .filter(|name| !name.trim().is_empty());
        self.remote_desktop.update_count = snapshot
            .full_update_requests
            .saturating_add(snapshot.incremental_update_requests);
        self.remote_desktop.full_update_requests = snapshot.full_update_requests;
        self.remote_desktop.incremental_update_requests = snapshot.incremental_update_requests;
        self.remote_desktop.last_update_rectangles =
            snapshot.last_update.map_or(0, |stats| stats.rectangles);
        self.remote_desktop.reconnect_count = snapshot.reconnect_count;
        self.remote_desktop.pointer_x = snapshot.pointer_x;
        self.remote_desktop.pointer_y = snapshot.pointer_y;
        self.remote_desktop.pointer_buttons = snapshot.pointer_buttons;
        self.remote_desktop.modifiers = snapshot.modifiers;
        self.remote_desktop.error = snapshot
            .error
            .as_deref()
            .map(normalize_remote_desktop_error);
        if let Some(buffer) = snapshot.framebuffer.as_ref() {
            let same_frame = matches!(
                self.remote_desktop.frame.as_ref(),
                Some(RemoteDesktopFrame::Native(existing)) if Arc::ptr_eq(existing, buffer)
            );
            if !same_frame {
                self.remote_desktop.frame_revision = snapshot.revision;
                self.remote_desktop
                    .set_frame(RemoteDesktopFrame::Native(Arc::clone(buffer)));
            }
            self.remote_desktop.frame_size = Some((buffer.width(), buffer.height()));
        }
        if snapshot.cut_text_revision > self.remote_desktop.cut_text_revision {
            self.remote_desktop.cut_text = snapshot.cut_text.clone();
            self.remote_desktop.cut_text_revision = snapshot.cut_text_revision;
        }
        if snapshot.cut_text_revision > self.remote_desktop.received_cut_revision {
            self.remote_desktop.received_cut_revision = snapshot.cut_text_revision;
            if let Some(text) = snapshot.cut_text.clone() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.remote_desktop.clipboard_received_count = self
                    .remote_desktop
                    .clipboard_received_count
                    .saturating_add(1);
                let notice = "已接收远端剪贴板并写入本机剪贴板".to_owned();
                self.remote_desktop.notice = Some(notice.clone());
                self.model.activity = notice;
            }
        }
        if previous_phase != self.remote_desktop.phase {
            match &self.remote_desktop.phase {
                RemoteDesktopPhase::Connected => {
                    let name = self
                        .remote_desktop
                        .active_target
                        .as_ref()
                        .map(|target| target.name.clone())
                        .unwrap_or_else(|| "远程桌面".to_owned());
                    let message = format!("远程桌面已连接 · {name}");
                    self.remote_desktop.notice = Some(message.clone());
                    self.model.activity = message;
                }
                RemoteDesktopPhase::Disconnected => {
                    let message = "远程桌面已断开，可点击重连恢复会话".to_owned();
                    self.remote_desktop.notice = Some(message.clone());
                    self.model.activity = message;
                }
                RemoteDesktopPhase::Failed(message) => {
                    self.model.activity = message.clone();
                }
                _ => {}
            }
        }
        cx.notify();
    }

    pub(super) fn disconnect_remote_desktop(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.remote_desktop.active_target.clone() else {
            return;
        };
        self.remote_desktop.error = None;
        self.remote_desktop.pointer_buttons = 0;
        self.remote_desktop.modifiers = VncModifiers::NONE;
        if self.remote_desktop.preview {
            self.remote_desktop.phase = RemoteDesktopPhase::Disconnected;
            let message = "预览模式：远程桌面已断开，可重新连接".to_owned();
            self.remote_desktop.notice = Some(message.clone());
            self.model.activity = message;
        } else if let Some(runtime) = self.open_runtime() {
            match runtime.remote_desktop_disconnect_blocking(&target.id) {
                Ok(()) => {
                    let message = "已发送断开请求".to_owned();
                    self.remote_desktop.notice = Some(message.clone());
                    self.model.activity = message;
                }
                Err(error) => {
                    let message = format!("断开远程桌面失败 ({}): {error}", error.code());
                    self.remote_desktop.error = Some(message.clone());
                    self.remote_desktop.notice = None;
                    self.model.activity = message;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn reconnect_remote_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.remote_desktop.active_target.clone() else {
            return;
        };
        self.remote_desktop.error = None;
        if self.remote_desktop.preview {
            self.remote_desktop.phase = RemoteDesktopPhase::Connected;
            self.remote_desktop.session_active = true;
            self.remote_desktop.reconnect_count =
                self.remote_desktop.reconnect_count.saturating_add(1);
            self.remote_desktop.update_count = self.remote_desktop.update_count.saturating_add(1);
            self.remote_desktop.pointer_buttons = 0;
            self.remote_desktop.modifiers = VncModifiers::NONE;
            let message = format!(
                "预览模式：已重连 {}（第 {} 次）",
                target.name, self.remote_desktop.reconnect_count
            );
            self.remote_desktop.notice = Some(message.clone());
            self.model.activity = message;
            cx.notify();
            return;
        }
        if !self.remote_desktop.session_active {
            self.connect_remote_desktop(target.id, window, cx);
            return;
        }
        if let Some(runtime) = self.open_runtime() {
            match runtime.remote_desktop_reconnect_blocking(&target.id, Some(3)) {
                Ok(()) => {
                    self.remote_desktop.phase = RemoteDesktopPhase::Reconnecting(1);
                    let message = "已请求重连远程桌面…".to_owned();
                    self.remote_desktop.notice = Some(message.clone());
                    self.model.activity = message;
                }
                Err(error) => {
                    let message = format!("请求远程桌面重连失败 ({}): {error}", error.code());
                    self.remote_desktop.error = Some(message.clone());
                    self.remote_desktop.notice = None;
                    self.model.activity = message;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn request_remote_desktop_full_update(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.remote_desktop.active_target.clone() else {
            return;
        };
        if self.remote_desktop.preview {
            self.remote_desktop.update_count = self.remote_desktop.update_count.saturating_add(1);
            self.remote_desktop.full_update_requests =
                self.remote_desktop.full_update_requests.saturating_add(1);
            let message = "预览模式：已请求完整帧刷新".to_owned();
            self.remote_desktop.notice = Some(message.clone());
            self.model.activity = message;
            cx.notify();
            return;
        }
        if let Some(runtime) = self.open_runtime() {
            match runtime.remote_desktop_request_full_update_blocking(&target.id) {
                Ok(()) => {
                    let message = "已请求完整帧刷新".to_owned();
                    self.remote_desktop.notice = Some(message);
                }
                Err(error) => {
                    self.remote_desktop.error =
                        Some(format!("请求完整帧刷新失败 ({}): {error}", error.code()));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_remote_desktop_fullscreen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.toggle_fullscreen();
        self.remote_desktop.fullscreen = window.is_fullscreen();
        cx.notify();
    }

    pub(super) fn toggle_remote_desktop_read_only(&mut self, cx: &mut Context<Self>) {
        self.update_remote_desktop_preferences(|target| target.read_only = !target.read_only, cx);
    }

    pub(super) fn toggle_remote_desktop_fit(&mut self, cx: &mut Context<Self>) {
        self.update_remote_desktop_preferences(
            |target| target.fit_to_window = !target.fit_to_window,
            cx,
        );
    }

    pub(super) fn adjust_remote_desktop_scale(&mut self, delta: i16, cx: &mut Context<Self>) {
        self.update_remote_desktop_preferences(
            move |target| {
                target.fit_to_window = false;
                let next = i32::from(target.scale_percent) + i32::from(delta);
                target.scale_percent = next.clamp(25, 400) as u16;
            },
            cx,
        );
    }

    fn update_remote_desktop_preferences(
        &mut self,
        mutate: impl FnOnce(&mut RemoteDesktopTargetConfig),
        cx: &mut Context<Self>,
    ) {
        let Some(original) = self.remote_desktop.active_target.clone() else {
            return;
        };
        let mut updated = original.clone();
        mutate(&mut updated);
        self.remote_desktop.active_target = Some(updated.clone());
        if let Some(entry) = self
            .remote_desktop
            .targets
            .iter_mut()
            .find(|target| target.id == updated.id)
        {
            *entry = updated.clone();
        }
        if self.remote_desktop.preview {
            self.remote_desktop.error = None;
            let message = format!(
                "预览模式：视图偏好已更新 · {}",
                if updated.fit_to_window {
                    "适应窗口".to_owned()
                } else {
                    format!("{}%", updated.scale_percent)
                }
            );
            self.remote_desktop.notice = Some(message.clone());
            self.model.activity = message;
            cx.notify();
            return;
        }
        if let Some(runtime) = self.open_runtime() {
            match runtime.save_remote_desktop_target_blocking(updated.clone()) {
                Ok(targets) => {
                    self.remote_desktop.targets = targets;
                    self.remote_desktop.error = None;
                    if self.remote_desktop.session_active {
                        let _ = runtime
                            .set_remote_desktop_read_only_blocking(&updated.id, updated.read_only);
                    }
                }
                Err(error) => {
                    self.remote_desktop.active_target = Some(original.clone());
                    if let Some(entry) = self
                        .remote_desktop
                        .targets
                        .iter_mut()
                        .find(|target| target.id == original.id)
                    {
                        *entry = original;
                    }
                    self.remote_desktop.error =
                        Some(format!("保存远程桌面偏好失败 ({}): {error}", error.code()));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn copy_remote_desktop_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.remote_desktop.cut_text.clone() else {
            self.remote_desktop.error = Some("远端尚未发送剪贴板文本".to_owned());
            cx.notify();
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let message = "已复制远端剪贴板文本".to_owned();
        self.remote_desktop.error = None;
        self.remote_desktop.notice = Some(message.clone());
        self.model.activity = message;
        cx.notify();
    }

    pub(super) fn send_remote_desktop_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.remote_desktop.clipboard_busy {
            return;
        }
        let Some(target) = self.remote_desktop.active_target.clone() else {
            return;
        };
        if self
            .remote_desktop
            .active_target
            .as_ref()
            .is_some_and(|target| target.read_only)
        {
            let message = "只读模式已阻止发送剪贴板".to_owned();
            self.remote_desktop.error = Some(message.clone());
            self.remote_desktop.notice = None;
            self.model.activity = message;
            cx.notify();
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            let message = "本机剪贴板没有可发送的文本".to_owned();
            self.remote_desktop.error = Some(message.clone());
            self.remote_desktop.notice = None;
            self.model.activity = message;
            cx.notify();
            return;
        };
        let text = SecretString::from(text);
        let char_count = match remote_desktop_clipboard_send_count(text.expose()) {
            Ok(char_count) => char_count,
            Err(message) => {
                self.remote_desktop.error = Some(message.clone());
                self.remote_desktop.notice = None;
                self.model.activity = message;
                cx.notify();
                return;
            }
        };
        self.remote_desktop.error = None;
        if self.remote_desktop.preview {
            self.remote_desktop.sent_clipboard_chars = char_count;
            let message = format!("预览模式：已模拟发送 {char_count} 个剪贴板字符");
            self.remote_desktop.notice = Some(message.clone());
            self.model.activity = message;
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        self.remote_desktop.clipboard_busy = true;
        self.remote_desktop.notice = Some("正在向远端发送剪贴板文本…".to_owned());
        self.model.activity = self.remote_desktop.notice.clone().unwrap_or_default();
        cx.notify();
        let target_id = target.id;
        let task = cx.background_executor().spawn(async move {
            runtime.send_remote_desktop_clipboard_blocking(&target_id, text.expose())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |shell, cx| {
                shell.finish_send_remote_clipboard(result, cx);
            });
        })
        .detach();
    }

    fn finish_send_remote_clipboard(
        &mut self,
        result: Result<usize, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        self.remote_desktop.clipboard_busy = false;
        match result {
            Ok(count) => {
                self.remote_desktop.sent_clipboard_chars = count;
                self.remote_desktop.error = None;
                let message = format!("已向远端发送 {count} 个剪贴板字符");
                self.remote_desktop.notice = Some(message.clone());
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("发送剪贴板失败 ({}): {error}", error.code());
                self.remote_desktop.error = Some(message.clone());
                self.remote_desktop.notice = None;
                self.model.activity = message;
            }
        }
        cx.notify();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteDesktopFlag {
    ReadOnly,
    Fit,
    ClearPassword,
}

pub(super) fn remote_desktop_target_from_editor(
    editor: &RemoteDesktopEditor,
    cx: &App,
) -> Result<RemoteDesktopTargetConfig, String> {
    let name = editor.name.read(cx).value().trim().to_owned();
    if name.is_empty() {
        return Err("请输入远程桌面名称".to_owned());
    }
    if name.chars().count() > 128 || name.chars().any(char::is_control) {
        return Err("远程桌面名称必须是 1–128 个非控制字符".to_owned());
    }
    let host = editor.host.read(cx).value().trim().to_owned();
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err("请输入不含空白字符的主机名或 IP".to_owned());
    }
    let port = editor
        .port
        .read(cx)
        .value()
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|port| *port > 0)
        .ok_or_else(|| "VNC 端口必须在 1–65535 之间".to_owned())?;
    let typed_password = editor.password.read(cx).value().to_string();
    let password = if !typed_password.is_empty() {
        let length = typed_password.chars().count();
        if length > 128 || typed_password.chars().any(char::is_control) {
            return Err("VNC 口令必须是 1–128 个非控制字符".to_owned());
        }
        Some(typed_password)
    } else if editor.clear_password {
        None
    } else {
        editor
            .existing
            .as_ref()
            .and_then(|target| target.password.clone())
    };
    let ssh_node = editor.ssh_node.read(cx).value().trim().to_owned();
    let ssh_node_id = (!ssh_node.is_empty()).then_some(ssh_node);
    if let Some(node_id) = ssh_node_id.as_deref()
        && (node_id.len() > 128
            || node_id
                .chars()
                .any(|character| character.is_control() || character.is_whitespace()))
    {
        return Err("SSH 隧道节点 ID 格式无效".to_owned());
    }
    let scale_percent = editor
        .scale_percent
        .read(cx)
        .value()
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|scale| (25..=400).contains(scale))
        .ok_or_else(|| "缩放比例必须在 25%–400% 之间".to_owned())?;
    let config = RemoteDesktopTargetConfig {
        id: editor
            .existing
            .as_ref()
            .map(|target| target.id.clone())
            .unwrap_or_default(),
        name,
        host,
        port,
        password,
        ssh_node_id,
        read_only: editor.read_only,
        fit_to_window: editor.fit_to_window,
        scale_percent,
    };
    let mut validation = config.clone();
    if validation.id.trim().is_empty() {
        validation.id = "pending-new-target".to_owned();
    }
    validation.validate().map_err(|error| error.to_string())?;
    Ok(config)
}

fn unique_preview_desktop_id(targets: &[RemoteDesktopTargetConfig]) -> String {
    let base = format!("desktop-preview-{}", preview_now_ms());
    let mut candidate = base.clone();
    let mut suffix = 1_u32;
    while targets.iter().any(|target| target.id == candidate) {
        candidate = format!("{base}-{suffix}");
        suffix = suffix.saturating_add(1);
    }
    candidate
}

fn remote_desktop_clipboard_send_count(text: &str) -> Result<usize, String> {
    if text.is_empty() {
        return Err("本机剪贴板没有可发送的文本".to_owned());
    }
    if text.chars().nth(MAX_SEND_CLIPBOARD_CHARS).is_some() {
        return Err(format!(
            "本机剪贴板文本过长，最多发送 {MAX_SEND_CLIPBOARD_CHARS} 个字符"
        ));
    }
    if text
        .chars()
        .any(|character| u32::from(character) > u32::from(u8::MAX))
    {
        return Err("本机剪贴板文本包含 ISO-8859-1 无法表示的字符，未发送".to_owned());
    }
    Ok(text.chars().count())
}

fn preview_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn preview_desktop_frame() -> PreviewFrame {
    let width = PREVIEW_FRAME_WIDTH;
    let height = PREVIEW_FRAME_HEIGHT;
    let mut rgba = vec![0_u8; usize::from(width) * usize::from(height) * 4];
    for y in 0..height {
        let shade = (17 + (y as u32 * 9 / u32::from(height))) as u8;
        let row_start = usize::from(y) * usize::from(width) * 4;
        for x in 0..width {
            let offset = row_start + usize::from(x) * 4;
            let wave = ((x / 32 + y / 32) % 7) as u8;
            rgba[offset] = shade.saturating_add(wave);
            rgba[offset + 1] = shade.saturating_add(11 + wave);
            rgba[offset + 2] = shade.saturating_add(24 + wave);
            rgba[offset + 3] = 255;
        }
    }
    fill_preview_rect(&mut rgba, width, 0, 0, width, 42, [25, 33, 48, 255]);
    fill_preview_rect(&mut rgba, width, 0, 42, 64, height - 42, [20, 27, 39, 255]);
    for index in 0..7_u16 {
        let y = 64 + index * 38;
        fill_preview_rect(
            &mut rgba,
            width,
            16,
            y,
            32,
            28,
            if index == 0 {
                [90, 167, 232, 255]
            } else {
                [58, 72, 94, 255]
            },
        );
    }
    fill_preview_rect(&mut rgba, width, 18, 11, 12, 12, [232, 192, 72, 255]);
    fill_preview_rect(&mut rgba, width, 40, 12, 140, 10, [190, 203, 222, 255]);
    fill_preview_rect(&mut rgba, width, 108, 74, 520, 340, [19, 27, 41, 255]);
    fill_preview_rect(&mut rgba, width, 108, 74, 520, 32, [45, 60, 84, 255]);
    for (index, color) in [
        [240, 120, 120, 255],
        [232, 192, 72, 255],
        [98, 206, 136, 255],
    ]
    .into_iter()
    .enumerate()
    {
        fill_preview_rect(&mut rgba, width, 122 + index as u16 * 15, 85, 9, 9, color);
    }
    for index in 0..8_u16 {
        let line_width = 340_u16.saturating_sub((index % 4) * 42);
        fill_preview_rect(
            &mut rgba,
            width,
            132,
            124 + index * 28,
            line_width,
            8,
            if index % 3 == 0 {
                [110, 160, 240, 255]
            } else {
                [96, 113, 139, 255]
            },
        );
    }
    fill_preview_rect(&mut rgba, width, 656, 74, 242, 164, [26, 37, 55, 255]);
    fill_preview_rect(&mut rgba, width, 656, 74, 242, 30, [42, 58, 82, 255]);
    let bars = [64_u16, 104, 80, 128, 96, 114, 74];
    for (index, bar_height) in bars.into_iter().enumerate() {
        fill_preview_rect(
            &mut rgba,
            width,
            678 + index as u16 * 29,
            214 - bar_height,
            17,
            bar_height,
            if index % 2 == 0 {
                [110, 160, 240, 255]
            } else {
                [176, 140, 240, 255]
            },
        );
    }
    fill_preview_rect(&mut rgba, width, 656, 258, 242, 156, [24, 35, 52, 255]);
    fill_preview_rect(&mut rgba, width, 656, 258, 242, 30, [42, 58, 82, 255]);
    for row in 0..4_u16 {
        fill_preview_rect(
            &mut rgba,
            width,
            674,
            306 + row * 24,
            150 - (row % 2) * 35,
            8,
            [95, 112, 138, 255],
        );
        fill_preview_rect(
            &mut rgba,
            width,
            846,
            303 + row * 24,
            34,
            14,
            if row == 0 {
                [98, 206, 136, 255]
            } else {
                [62, 77, 100, 255]
            },
        );
    }
    fill_preview_rect(&mut rgba, width, 108, 436, 790, 48, [25, 34, 51, 255]);
    fill_preview_rect(&mut rgba, width, 130, 452, 190, 10, [143, 160, 186, 255]);
    fill_preview_rect(&mut rgba, width, 852, 450, 24, 14, [98, 206, 136, 255]);
    fill_preview_rect(&mut rgba, width, 760, 452, 80, 8, [70, 86, 112, 255]);
    PreviewFrame {
        width,
        height,
        rgba,
    }
}

fn fill_preview_rect(
    rgba: &mut [u8],
    stride_width: u16,
    x: u16,
    y: u16,
    width: u16,
    height: u16,
    color: [u8; 4],
) {
    let right = x.saturating_add(width).min(stride_width);
    let bottom = y.saturating_add(height);
    for row in y..bottom {
        let start = (usize::from(row) * usize::from(stride_width) + usize::from(x)) * 4;
        let end = (usize::from(row) * usize::from(stride_width) + usize::from(right)) * 4;
        for pixel in rgba[start..end].as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&color);
        }
    }
}

pub(super) fn encode_rgba_png(width: u16, height: u16, rgba: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("帧尺寸不能为 0".to_owned());
    }
    let expected = usize::from(width)
        .checked_mul(usize::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "帧尺寸溢出".to_owned())?;
    if rgba.len() != expected {
        return Err("RGBA 帧长度与尺寸不匹配".to_owned());
    }
    let (output_width, output_height) = if width.max(height) > MAX_IMAGE_EDGE {
        let scale = f32::from(MAX_IMAGE_EDGE) / f32::from(width.max(height));
        (
            (f32::from(width) * scale).round().max(1.0) as u16,
            (f32::from(height) * scale).round().max(1.0) as u16,
        )
    } else {
        (width, height)
    };
    let raw_len = usize::from(output_width)
        .checked_mul(usize::from(output_height))
        .and_then(|pixels| pixels.checked_mul(4))
        .and_then(|bytes| bytes.checked_add(usize::from(output_height)))
        .ok_or_else(|| "PNG 缓冲区溢出".to_owned())?;
    let mut raw = Vec::with_capacity(raw_len);
    for output_y in 0..output_height {
        raw.push(0);
        let source_y = usize::from(output_y) * usize::from(height) / usize::from(output_height);
        for output_x in 0..output_width {
            let source_x = usize::from(output_x) * usize::from(width) / usize::from(output_width);
            let offset = (source_y * usize::from(width) + source_x) * 4;
            raw.extend_from_slice(&rgba[offset..offset + 4]);
        }
    }
    let compressed = zlib_store(&raw);
    let mut png = Vec::with_capacity(compressed.len() + 128);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&u32::from(output_width).to_be_bytes());
    ihdr.extend_from_slice(&u32::from(output_height).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &compressed);
    write_png_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

fn zlib_store(raw: &[u8]) -> Vec<u8> {
    let block_count = raw.len().div_ceil(65_535).max(1);
    let mut zlib = Vec::with_capacity(raw.len() + block_count * 5 + 6);
    zlib.extend_from_slice(&[0x78, 0x01]);
    if raw.is_empty() {
        zlib.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    } else {
        let mut chunks = raw.chunks(65_535).peekable();
        while let Some(chunk) = chunks.next() {
            let final_block = chunks.peek().is_none();
            zlib.push(u8::from(final_block));
            let length = chunk.len() as u16;
            zlib.extend_from_slice(&length.to_le_bytes());
            zlib.extend_from_slice(&(!length).to_le_bytes());
            zlib.extend_from_slice(chunk);
        }
    }
    zlib.extend_from_slice(&adler32(raw).to_be_bytes());
    zlib
}

fn write_png_chunk(output: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    output.extend_from_slice(&(data.len() as u32).to_be_bytes());
    output.extend_from_slice(kind);
    output.extend_from_slice(data);
    let mut crc = Crc32::new();
    crc.update(kind);
    crc.update(data);
    output.extend_from_slice(&crc.finish().to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1_u32;
    let mut b = 0_u32;
    for chunk in data.chunks(5_552) {
        for byte in chunk {
            a += u32::from(*byte);
            b += a;
        }
        a %= 65_521;
        b %= 65_521;
    }
    (b << 16) | a
}

struct Crc32 {
    value: u32,
}

impl Crc32 {
    fn new() -> Self {
        Self { value: 0xffff_ffff }
    }

    fn update(&mut self, data: &[u8]) {
        for byte in data {
            let mut value = (self.value ^ u32::from(*byte)) & 0xff;
            for _ in 0..8 {
                value = if value & 1 != 0 {
                    (value >> 1) ^ 0xedb8_8320
                } else {
                    value >> 1
                };
            }
            self.value = (self.value >> 8) ^ value;
        }
    }

    fn finish(self) -> u32 {
        !self.value
    }
}

pub(super) fn remote_desktop_key_to_keysym(event: &KeyDownEvent) -> Option<u32> {
    remote_desktop_keysym(
        event.keystroke.key.as_str(),
        event.keystroke.key_char.as_deref(),
    )
}

pub(super) fn remote_desktop_key_up_to_keysym(event: &KeyUpEvent) -> Option<u32> {
    remote_desktop_keysym(
        event.keystroke.key.as_str(),
        event.keystroke.key_char.as_deref(),
    )
}

fn remote_desktop_keysym(key: &str, key_char: Option<&str>) -> Option<u32> {
    if let Some(keysym) = keysym_for_key(key) {
        return Some(keysym);
    }
    if let Some(character) = key_char.and_then(|value| value.chars().next())
        && let Some(keysym) = text_keysym(character)
    {
        return Some(keysym);
    }
    key.chars()
        .next()
        .filter(|_| key.chars().count() == 1)
        .and_then(text_keysym)
}

fn text_keysym(character: char) -> Option<u32> {
    match character {
        '\n' | '\r' => Some(0xff0d),
        '\t' => Some(0xff09),
        '\u{8}' => Some(0xff08),
        _ if character.is_control() => None,
        character => keysym_for_char(character).or_else(|| {
            let code = u32::from(character);
            (code > 0xff && code <= 0x10ffff).then_some(0x0100_0000 | code)
        }),
    }
}

fn remote_modifiers(modifiers: Modifiers) -> VncModifiers {
    let mut bits = VncModifiers::NONE;
    if modifiers.shift {
        bits = VncModifiers::from_bits(bits.bits() | VncModifiers::SHIFT.bits());
    }
    if modifiers.control {
        bits = VncModifiers::from_bits(bits.bits() | VncModifiers::CONTROL.bits());
    }
    if modifiers.alt {
        bits = VncModifiers::from_bits(bits.bits() | VncModifiers::ALT.bits());
    }
    if modifiers.platform {
        bits = VncModifiers::from_bits(bits.bits() | VncModifiers::META.bits());
    }
    bits
}

pub(super) fn remote_desktop_button_mask(button: MouseButton, pressed: bool) -> u8 {
    let bit = match button {
        MouseButton::Left => 0x01,
        MouseButton::Middle => 0x02,
        MouseButton::Right => 0x04,
        MouseButton::Navigate(NavigationDirection::Back) => 0x08,
        MouseButton::Navigate(NavigationDirection::Forward) => 0x10,
    };
    if pressed { bit } else { 0 }
}

pub(super) fn remote_desktop_scroll_steps(event: &ScrollEvent) -> (usize, u8) {
    let delta = match event.delta {
        ScrollDelta::Pixels(delta) => delta.y.as_f32(),
        ScrollDelta::Lines(delta) => delta.y * 50.0,
    };
    if delta == 0.0 {
        return (0, 0);
    }
    let steps = ((delta.abs() / 50.0).ceil() as usize).clamp(1, 10);
    let button = if delta > 0.0 { 0x08 } else { 0x10 };
    (steps, button)
}

pub(super) fn remote_desktop_surface_metrics(
    bounds: Bounds<Pixels>,
    frame_width: u16,
    frame_height: u16,
    fit_to_window: bool,
    scale_percent: u16,
) -> Option<(f32, f32, f32, f32)> {
    if frame_width == 0 || frame_height == 0 {
        return None;
    }
    let available_width = bounds.size.width.as_f32();
    let available_height = bounds.size.height.as_f32();
    if available_width <= 0.0 || available_height <= 0.0 {
        return None;
    }
    let frame_width = f32::from(frame_width);
    let frame_height = f32::from(frame_height);
    let scale = if fit_to_window {
        (available_width / frame_width).min(available_height / frame_height)
    } else {
        f32::from(scale_percent) / 100.0
    };
    let width = frame_width * scale;
    let height = frame_height * scale;
    let origin_x = bounds.origin.x.as_f32() + (available_width - width) / 2.0;
    let origin_y = bounds.origin.y.as_f32() + (available_height - height) / 2.0;
    Some((origin_x, origin_y, width, height))
}

pub(super) fn remote_desktop_pointer_coordinates(
    bounds: Bounds<Pixels>,
    position: Point<Pixels>,
    frame_width: u16,
    frame_height: u16,
    fit_to_window: bool,
    scale_percent: u16,
) -> Option<(u16, u16)> {
    let (origin_x, origin_y, width, height) = remote_desktop_surface_metrics(
        bounds,
        frame_width,
        frame_height,
        fit_to_window,
        scale_percent,
    )?;
    let x = position.x.as_f32() - origin_x;
    let y = position.y.as_f32() - origin_y;
    if x < 0.0 || y < 0.0 || x >= width || y >= height {
        return None;
    }
    let remote_x = ((x / width) * f32::from(frame_width)).floor() as u16;
    let remote_y = ((y / height) * f32::from(frame_height)).floor() as u16;
    Some((
        remote_x.min(frame_width.saturating_sub(1)),
        remote_y.min(frame_height.saturating_sub(1)),
    ))
}

impl OrbitShell {
    fn remote_desktop_writable(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.remote_desktop.active_target.as_ref() else {
            return false;
        };
        if target.read_only {
            self.remote_desktop.blocked_inputs =
                self.remote_desktop.blocked_inputs.saturating_add(1);
            self.remote_desktop.last_input = Some("只读模式已阻止远程输入".to_owned());
            cx.notify();
            return false;
        }
        self.remote_desktop.phase.is_connected()
    }

    fn remote_desktop_pointer_position(&self, position: Point<Pixels>) -> Option<(u16, u16)> {
        let bounds = self.remote_desktop.bounds.get()?;
        let (frame_width, frame_height) = self.remote_desktop.frame_size?;
        let target = self.remote_desktop.active_target.as_ref()?;
        remote_desktop_pointer_coordinates(
            bounds,
            position,
            frame_width,
            frame_height,
            target.fit_to_window,
            target.scale_percent,
        )
    }

    fn send_remote_desktop_pointer(
        &mut self,
        position: Point<Pixels>,
        button_mask: u8,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        if !self.remote_desktop_writable(cx) {
            return;
        }
        let Some((x, y)) = self.remote_desktop_pointer_position(position) else {
            return;
        };
        if self.remote_desktop.preview {
            self.remote_desktop.pointer_x = x;
            self.remote_desktop.pointer_y = y;
            self.remote_desktop.pointer_buttons = button_mask;
            self.remote_desktop.modifiers = remote_modifiers(modifiers);
            self.remote_desktop.pointer_events =
                self.remote_desktop.pointer_events.saturating_add(1);
            self.remote_desktop.last_input =
                Some(format!("指针 ({x}, {y}) · 按钮 0x{button_mask:02x}"));
            cx.notify();
            return;
        }
        let Some(target) = self.remote_desktop.active_target.as_ref() else {
            return;
        };
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let event = VncPointerEvent {
            x,
            y,
            button_mask,
            modifiers: remote_modifiers(modifiers),
        };
        match runtime.remote_desktop_pointer_blocking(&target.id, event) {
            Ok(()) => {
                self.remote_desktop.pointer_x = x;
                self.remote_desktop.pointer_y = y;
                self.remote_desktop.pointer_buttons = button_mask;
                self.remote_desktop.modifiers = remote_modifiers(modifiers);
                self.remote_desktop.pointer_events =
                    self.remote_desktop.pointer_events.saturating_add(1);
                self.remote_desktop.last_input =
                    Some(format!("指针 ({x}, {y}) · 按钮 0x{button_mask:02x}"));
                self.remote_desktop.error = None;
            }
            Err(error) => {
                let message = format!("发送远程指针事件失败 ({}): {error}", error.code());
                self.remote_desktop.error = Some(message.clone());
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    pub(super) fn handle_remote_desktop_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(focus) = self.remote_desktop.focus.clone() {
            window.focus(&focus, cx);
        }
        if !self.remote_desktop_writable(cx) {
            return;
        }
        let bit = remote_desktop_button_mask(event.button, true);
        let mask = self.remote_desktop.pointer_buttons | bit;
        self.send_remote_desktop_pointer(event.position, mask, event.modifiers, cx);
        cx.stop_propagation();
    }

    pub(super) fn handle_remote_desktop_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.remote_desktop_writable(cx) {
            return;
        }
        let bit = remote_desktop_button_mask(event.button, true);
        let mask = self.remote_desktop.pointer_buttons & !bit;
        self.send_remote_desktop_pointer(event.position, mask, event.modifiers, cx);
    }

    pub(super) fn handle_remote_desktop_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if self.remote_desktop.active_target.is_none() || !self.remote_desktop.phase.is_connected()
        {
            return;
        }
        if let Some((x, y)) = self.remote_desktop_pointer_position(event.position) {
            self.remote_desktop.pointer_x = x;
            self.remote_desktop.pointer_y = y;
        }
        let Some(target) = self.remote_desktop.active_target.as_ref() else {
            return;
        };
        if target.read_only {
            return;
        }
        let mask = if let Some(button) = event.pressed_button {
            self.remote_desktop.pointer_buttons | remote_desktop_button_mask(button, true)
        } else {
            self.remote_desktop.pointer_buttons
        };
        self.send_remote_desktop_pointer(event.position, mask, event.modifiers, cx);
    }

    pub(super) fn handle_remote_desktop_scroll(
        &mut self,
        event: &ScrollEvent,
        cx: &mut Context<Self>,
    ) {
        let Some((steps, button)) = Some(remote_desktop_scroll_steps(event)) else {
            return;
        };
        if steps == 0 {
            return;
        }
        if !self.remote_desktop_writable(cx) {
            return;
        }
        let Some((x, y)) = self.remote_desktop_pointer_position(event.position) else {
            return;
        };
        let base_mask = self.remote_desktop.pointer_buttons;
        let modifiers = remote_modifiers(event.modifiers);
        if self.remote_desktop.preview {
            self.remote_desktop.wheel_events = self
                .remote_desktop
                .wheel_events
                .saturating_add(steps as u64);
            self.remote_desktop.pointer_events = self
                .remote_desktop
                .pointer_events
                .saturating_add((steps * 2) as u64);
            self.remote_desktop.last_input = Some(format!(
                "滚轮{} ×{steps} @ ({x}, {y})",
                if button == 0x08 { "上" } else { "下" }
            ));
            cx.notify();
            return;
        }
        let Some(target) = self.remote_desktop.active_target.as_ref() else {
            return;
        };
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        for _ in 0..steps {
            for button_mask in [base_mask | button, base_mask] {
                let result = runtime.remote_desktop_pointer_blocking(
                    &target.id,
                    VncPointerEvent {
                        x,
                        y,
                        button_mask,
                        modifiers,
                    },
                );
                if let Err(error) = result {
                    let message = format!("发送远程滚轮事件失败 ({}): {error}", error.code());
                    self.remote_desktop.error = Some(message.clone());
                    self.model.activity = message;
                    cx.notify();
                    return;
                }
                self.remote_desktop.pointer_events =
                    self.remote_desktop.pointer_events.saturating_add(1);
            }
        }
        self.remote_desktop.wheel_events = self
            .remote_desktop
            .wheel_events
            .saturating_add(steps as u64);
        self.remote_desktop.last_input = Some(format!(
            "滚轮{} ×{steps} @ ({x}, {y})",
            if button == 0x08 { "上" } else { "下" }
        ));
        self.remote_desktop.error = None;
        cx.notify();
    }

    fn send_remote_desktop_keysym(
        &mut self,
        keysym: u32,
        down: bool,
        _cx: &mut Context<Self>,
    ) -> bool {
        if self.remote_desktop.preview {
            return true;
        }
        let Some(target) = self.remote_desktop.active_target.as_ref() else {
            return false;
        };
        let Some(runtime) = self.open_runtime() else {
            return false;
        };
        match runtime.remote_desktop_key_blocking(&target.id, keysym, down) {
            Ok(()) => {
                self.remote_desktop.error = None;
                true
            }
            Err(error) => {
                let message = format!("发送远程按键失败 ({}): {error}", error.code());
                self.remote_desktop.error = Some(message.clone());
                self.model.activity = message;
                false
            }
        }
    }

    fn sync_remote_desktop_modifiers(
        &mut self,
        desired: VncModifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = self.remote_desktop.modifiers;
        for (modifier, keysym) in [
            (VncModifiers::SHIFT, 0xffe1_u32),
            (VncModifiers::CONTROL, 0xffe3),
            (VncModifiers::ALT, 0xffe9),
            (VncModifiers::META, 0xffeb),
        ] {
            let wanted = desired.bits() & modifier.bits() != 0;
            let active = current.bits() & modifier.bits() != 0;
            if wanted != active && !self.send_remote_desktop_keysym(keysym, wanted, cx) {
                return false;
            }
        }
        self.remote_desktop.modifiers = desired;
        true
    }

    pub(super) fn handle_remote_desktop_key_down(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        if self
            .remote_desktop
            .active_target
            .as_ref()
            .is_some_and(|target| target.read_only)
        {
            self.remote_desktop.blocked_inputs =
                self.remote_desktop.blocked_inputs.saturating_add(1);
            self.remote_desktop.last_input = Some("只读模式已阻止键盘输入".to_owned());
            cx.notify();
            return;
        }
        if !self.remote_desktop.phase.is_connected() {
            return;
        }
        let Some(keysym) = remote_desktop_key_to_keysym(event) else {
            return;
        };
        if let Some(modifier) = modifier_bit_for_keysym(keysym) {
            let desired =
                VncModifiers::from_bits(self.remote_desktop.modifiers.bits() | modifier.bits());
            if !self.send_remote_desktop_keysym(keysym, true, cx) {
                cx.notify();
                return;
            }
            self.remote_desktop.modifiers = desired;
        } else {
            let desired = remote_modifiers(event.keystroke.modifiers);
            if !self.sync_remote_desktop_modifiers(desired, cx) {
                cx.notify();
                return;
            }
            if !self.send_remote_desktop_keysym(keysym, true, cx) {
                cx.notify();
                return;
            }
        }
        self.remote_desktop.key_events = self.remote_desktop.key_events.saturating_add(1);
        self.remote_desktop.last_input = Some(format!("按键 ↓ 0x{keysym:08x}"));
        cx.notify();
    }

    pub(super) fn handle_remote_desktop_key_up(
        &mut self,
        event: &KeyUpEvent,
        cx: &mut Context<Self>,
    ) {
        if self
            .remote_desktop
            .active_target
            .as_ref()
            .is_some_and(|target| target.read_only)
        {
            return;
        }
        if !self.remote_desktop.phase.is_connected() {
            return;
        }
        let Some(keysym) = remote_desktop_key_up_to_keysym(event) else {
            return;
        };
        if let Some(modifier) = modifier_bit_for_keysym(keysym) {
            if !self.send_remote_desktop_keysym(keysym, false, cx) {
                cx.notify();
                return;
            }
            self.remote_desktop.modifiers =
                VncModifiers::from_bits(self.remote_desktop.modifiers.bits() & !modifier.bits());
        } else {
            if !self.send_remote_desktop_keysym(keysym, false, cx) {
                cx.notify();
                return;
            }
            let desired = remote_modifiers(event.keystroke.modifiers);
            if !self.sync_remote_desktop_modifiers(desired, cx) {
                cx.notify();
                return;
            }
        }
        self.remote_desktop.key_events = self.remote_desktop.key_events.saturating_add(1);
        self.remote_desktop.last_input = Some(format!("按键 ↑ 0x{keysym:08x}"));
        cx.notify();
    }
}

fn modifier_bit_for_keysym(keysym: u32) -> Option<VncModifiers> {
    Some(match keysym {
        0xffe1 | 0xffe2 => VncModifiers::SHIFT,
        0xffe3 | 0xffe4 => VncModifiers::CONTROL,
        0xffe9 | 0xffea => VncModifiers::ALT,
        0xffeb | 0xffec => VncModifiers::META,
        _ => return None,
    })
}

impl OrbitShell {
    pub(super) fn remote_desktop_view(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(node) = self.model.selected()
            && !node.supports_ssh_features()
        {
            return h_flex()
                .id("remote-desktop-protocol-gate")
                .relative()
                .flex_1()
                .min_w(px(0.))
                .min_h_0()
                .h_full()
                .bg(theme::canvas())
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.))
                        .min_h_0()
                        .p(px(20.))
                        .child(gate_panel(
                            "协议不支持 · 远程桌面已禁用",
                            "远程桌面与可选 SSH 隧道仅支持 SSH 节点；FTP、FTPS 与 Telnet 不提供图形会话入口。",
                            IconName::MonitorPlay,
                        )),
                )
                .child(self.session_rail(cx))
                .test_support()
                .into_any_element();
        }
        let target_count = self.remote_desktop.targets.len();
        let selected_id = self.remote_desktop.selected_target_id.clone().or_else(|| {
            self.remote_desktop
                .targets
                .first()
                .map(|target| target.id.clone())
        });
        let connected = self.remote_desktop.phase.is_connected();

        let mut root = v_flex()
            .id("remote-desktop-view")
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .bg(theme::canvas())
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(11.))
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(10.))
                    .child(icon_tile(IconName::MonitorPlay, theme::blue(), 38.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child("远程桌面"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme::text_muted())
                                    .child(format!(
                                        "{} 个 VNC 目标 · {} · 原生 RGBA 帧与 SSH 隧道",
                                        target_count,
                                        if connected {
                                            "当前会话已连接"
                                        } else {
                                            "等待连接"
                                        }
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(999.))
                            .bg(if self.remote_desktop.preview {
                                theme::warning().opacity(0.10)
                            } else {
                                theme::success().opacity(0.10)
                            })
                            .border_1()
                            .border_color(if self.remote_desktop.preview {
                                theme::warning().opacity(0.25)
                            } else {
                                theme::success().opacity(0.25)
                            })
                            .text_size(px(10.))
                            .font_medium()
                            .text_color(if self.remote_desktop.preview {
                                theme::warning()
                            } else {
                                theme::success()
                            })
                            .child(if self.remote_desktop.preview {
                                "可交互预览"
                            } else {
                                "本地加密配置"
                            }),
                    )
                    .child(
                        Button::new("remote-desktop-new")
                            .primary()
                            .h(px(30.))
                            .px(px(10.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_remote_desktop_editor(None, window, cx);
                            }))
                            .label("新建目标"),
                    ),
            );
        if self.remote_desktop.preview {
            root = root.child(
                div()
                    .id("remote-desktop-preview-banner")
                    .px(px(20.))
                    .pb(px(9.))
                    .child(notice_banner(
                        theme::warning(),
                        IconName::Info,
                        "预览模式：连接、输入与剪贴板仅模拟内存流程；连接首个示例目标会生成原生演示帧，不会访问网络。",
                    ))
                    .test_support(),
            );
        }
        if let Some(error) = self.remote_desktop.error.clone() {
            root = root.child(
                div()
                    .id("remote-desktop-error")
                    .px(px(20.))
                    .pb(px(9.))
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }
        if let Some(notice) = self.remote_desktop.notice.clone() {
            root = root.child(
                div()
                    .id("remote-desktop-notice")
                    .px(px(20.))
                    .pb(px(9.))
                    .child(notice_banner(
                        theme::success(),
                        IconName::CircleCheck,
                        notice,
                    ))
                    .test_support(),
            );
        }

        let mut target_list = v_flex()
            .id("remote-desktop-target-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(9.))
            .p(px(10.))
            .test_support();
        if self.remote_desktop.targets.is_empty() {
            target_list = target_list.child(
                v_flex()
                    .id("remote-desktop-target-empty")
                    .flex_1()
                    .min_h(px(280.))
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(icon_tile(
                        IconName::MonitorSmartphone,
                        theme::text_muted(),
                        44.,
                    ))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_semibold()
                            .text_color(theme::text_body())
                            .child("还没有远程桌面"),
                    )
                    .child(
                        div()
                            .max_w(px(220.))
                            .text_center()
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child("添加 VNC 目标，直连或经已固定密钥的 SSH 节点访问。"),
                    )
                    .test_support(),
            );
        } else {
            target_list = target_list.children(
                self.remote_desktop
                    .targets
                    .iter()
                    .map(|target| self.remote_desktop_target_card(target, cx)),
            );
        }
        let target_panel = v_flex()
            .w(px(300.))
            .flex_shrink_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface())
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(11.))
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(theme::icon(IconName::Monitor, 15., theme::blue()))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child("VNC 目标"),
                    )
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(999.))
                            .bg(theme::surface_raised())
                            .text_size(px(9.5))
                            .text_color(theme::text_muted())
                            .child(target_count.to_string()),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("remote-desktop-refresh-targets")
                            .ghost()
                            .h(px(28.))
                            .px(px(7.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_remote_desktop(cx);
                            }))
                            .child(theme::icon(IconName::RefreshCw, 12., theme::text_muted())),
                    ),
            )
            .child(target_list);

        let workspace = if self.remote_desktop.targets.is_empty() {
            self.remote_desktop_empty_workspace(cx)
        } else if let Some(active) = self.remote_desktop.active_target.as_ref() {
            self.remote_desktop_session_workspace(active, cx)
        } else {
            self.remote_desktop_idle_workspace(selected_id.as_deref(), cx)
        };

        root.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .gap(px(12.))
                .px(px(20.))
                .pb(px(16.))
                .child(target_panel)
                .child(workspace),
        )
        .test_support()
        .into_any_element()
    }

    fn remote_desktop_target_card(
        &self,
        target: &RemoteDesktopTargetConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self
            .remote_desktop
            .active_target
            .as_ref()
            .is_some_and(|active| active.id == target.id);
        let selected =
            self.remote_desktop.selected_target_id.as_deref() == Some(target.id.as_str());
        let connected = active && self.remote_desktop.phase.is_connected();
        let busy = self.remote_desktop.busy_target_id.as_deref() == Some(target.id.as_str());
        let any_busy = self.remote_desktop.busy_target_id.is_some();
        let connectable_same = active && self.remote_desktop.phase.is_active_transport();
        let deleting = self.remote_desktop.delete_confirm.as_deref() == Some(target.id.as_str());
        let test_state = self.remote_desktop.test_states.get(&target.id).cloned();
        let id_select = target.id.clone();
        let id_connect = target.id.clone();
        let id_test = target.id.clone();
        let id_edit = target.id.clone();
        let id_delete = target.id.clone();
        let id_confirm = target.id.clone();
        let id_cancel = target.id.clone();
        let edit_target = target.clone();
        let phase = if active {
            Some(self.remote_desktop.phase.clone())
        } else {
            None
        };
        let phase_tone = phase
            .as_ref()
            .map(remote_desktop_phase_color)
            .unwrap_or(theme::text_faint());
        let connect_label = if active && connected {
            "已连接"
        } else if active && matches!(self.remote_desktop.phase, RemoteDesktopPhase::Connecting) {
            "连接中…"
        } else if active
            && matches!(
                self.remote_desktop.phase,
                RemoteDesktopPhase::Disconnected | RemoteDesktopPhase::Failed(_)
            )
        {
            "重新连接"
        } else {
            "连接"
        };
        let mut card = v_flex()
            .id(format!("remote-desktop-target-{}", target.id))
            .flex_shrink_0()
            .p(px(10.))
            .gap(px(7.))
            .rounded(px(10.))
            .border_1()
            .border_color(if active {
                theme::blue().opacity(0.55)
            } else if selected {
                theme::accent().opacity(0.35)
            } else {
                theme::hairline_soft()
            })
            .bg(if active {
                theme::blue().opacity(0.08)
            } else if selected {
                theme::surface_raised().opacity(0.62)
            } else {
                theme::surface_raised().opacity(0.42)
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_remote_desktop_target(id_select.clone(), cx);
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon_tile(
                        IconName::MonitorPlay,
                        if target.read_only {
                            theme::violet()
                        } else {
                            theme::blue()
                        },
                        31.,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child(target.name.clone()),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(9.5))
                                    .text_color(theme::text_muted())
                                    .child(format!("{}:{}", target.host, target.port)),
                            ),
                    )
                    .child(div().size(px(8.)).rounded(px(999.)).bg(phase_tone)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .child(remote_desktop_badge(
                        if target.ssh_node_id.is_some() {
                            "SSH 隧道"
                        } else {
                            "直连"
                        },
                        if target.ssh_node_id.is_some() {
                            theme::success()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .when(target.read_only, |this| {
                        this.child(remote_desktop_badge("只读", theme::violet()))
                    })
                    .child(remote_desktop_badge(
                        if target.fit_to_window {
                            "适应窗口".to_owned()
                        } else {
                            format!("{}%", target.scale_percent)
                        },
                        theme::text_muted(),
                    )),
            )
            .when(active, |this| {
                this.child(
                    h_flex()
                        .items_center()
                        .gap(px(5.))
                        .child(theme::icon(IconName::Activity, 10., phase_tone))
                        .child(
                            div().text_size(px(9.5)).text_color(phase_tone).child(
                                phase
                                    .as_ref()
                                    .map(RemoteDesktopPhase::label)
                                    .unwrap_or_default(),
                            ),
                        ),
                )
            })
            .when_some(test_state, |this, state| {
                let (tone, icon, message) = match state {
                    RemoteDesktopTestState::Testing => (
                        theme::warning(),
                        IconName::LoaderCircle,
                        "正在测试连接…".to_owned(),
                    ),
                    RemoteDesktopTestState::Success(message) => {
                        (theme::success(), IconName::CircleCheck, message)
                    }
                    RemoteDesktopTestState::Failed(message) => {
                        (theme::danger(), IconName::CircleAlert, message)
                    }
                };
                this.child(
                    h_flex()
                        .items_center()
                        .gap(px(5.))
                        .child(theme::icon(icon, 11., tone))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(9.5))
                                .text_color(tone)
                                .child(message),
                        ),
                )
            })
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        Button::new(format!("remote-desktop-connect-{id_connect}"))
                            .primary()
                            .h(px(27.))
                            .px(px(8.))
                            .disabled(any_busy || connectable_same)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.connect_remote_desktop(id_connect.clone(), window, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_semibold()
                                    .text_color(if any_busy || connectable_same {
                                        theme::text_faint()
                                    } else {
                                        theme::accent_ink()
                                    })
                                    .child(connect_label),
                            ),
                    )
                    .child(
                        Button::new(format!("remote-desktop-test-{id_test}"))
                            .secondary()
                            .h(px(27.))
                            .px(px(7.))
                            .disabled(self.remote_desktop.busy_target_id.is_some())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.test_remote_desktop_target(id_test.clone(), cx);
                            }))
                            .label("测试"),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new(format!("remote-desktop-edit-{id_edit}"))
                            .ghost()
                            .h(px(27.))
                            .px(px(6.))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_remote_desktop_editor(Some(&edit_target), window, cx);
                            }))
                            .child(theme::icon(IconName::Pencil, 12., theme::text_muted())),
                    )
                    .child(
                        Button::new(format!("remote-desktop-delete-{id_delete}"))
                            .ghost()
                            .h(px(27.))
                            .px(px(6.))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_remote_desktop_target(id_delete.clone(), cx);
                            }))
                            .child(theme::icon(IconName::Trash, 12., theme::danger())),
                    ),
            );
        if deleting {
            card = card.child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .p(px(7.))
                    .rounded(px(7.))
                    .bg(theme::danger().opacity(0.08))
                    .border_1()
                    .border_color(theme::danger().opacity(0.28))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(9.5))
                            .text_color(theme::danger())
                            .child("删除目标会清除其加密口令；活动连接将先关闭。"),
                    )
                    .child(
                        Button::new(format!("remote-desktop-delete-cancel-{id_cancel}"))
                            .ghost()
                            .h(px(25.))
                            .px(px(7.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_delete_remote_desktop_target(cx);
                            }))
                            .label("取消"),
                    )
                    .child(
                        Button::new(format!("remote-desktop-delete-confirm-{id_confirm}"))
                            .primary()
                            .h(px(25.))
                            .px(px(7.))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_delete_remote_desktop_target(
                                    id_confirm.clone(),
                                    window,
                                    cx,
                                );
                            }))
                            .label("确认删除"),
                    ),
            );
        }
        card.test_support().into_any_element()
    }

    fn remote_desktop_empty_workspace(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .id("remote-desktop-empty")
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface())
            .child(icon_tile(IconName::MonitorPlay, theme::blue(), 52.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child("还没有远程桌面目标"),
            )
            .child(
                div()
                    .max_w(px(420.))
                    .text_center()
                    .text_size(px(11.))
                    .text_color(theme::text_muted())
                    .child("创建 VNC 目标并保存加密口令；既可直接连接，也可选择已有 SSH 节点建立 direct-tcpip 隧道。"),
            )
            .child(
                Button::new("remote-desktop-empty-new")
                    .primary()
                    .h(px(34.))
                    .px(px(14.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_remote_desktop_editor(None, window, cx);
                    }))
                    .label("新建远程桌面"),
            )
            .test_support()
            .into_any_element()
    }

    fn remote_desktop_idle_workspace(
        &self,
        selected_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = selected_id
            .and_then(|id| {
                self.remote_desktop
                    .targets
                    .iter()
                    .find(|target| target.id == id)
            })
            .cloned();
        let mut panel = v_flex()
            .id("remote-desktop-idle")
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface());
        if let Some(target) = target {
            let target_id = target.id.clone();
            panel = panel
                .child(icon_tile(IconName::MonitorPlay, theme::blue(), 52.))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child(target.name.clone()),
                )
                .child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(11.))
                        .text_color(theme::text_muted())
                        .child(format!("{}:{}", target.host, target.port)),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.))
                        .when_some(target.ssh_node_id.clone(), |this, node_id| {
                            this.child(remote_desktop_badge(
                                format!("SSH · {node_id}"),
                                theme::success(),
                            ))
                        })
                        .when(target.read_only, |this| {
                            this.child(remote_desktop_badge("只读", theme::violet()))
                        })
                        .child(remote_desktop_badge(
                            if target.fit_to_window {
                                "适应窗口".to_owned()
                            } else {
                                format!("{}%", target.scale_percent)
                            },
                            theme::text_muted(),
                        )),
                )
                .child(
                    div()
                        .max_w(px(440.))
                        .text_center()
                        .text_size(px(10.5))
                        .text_color(theme::text_faint())
                        .child("连接后将创建原生 VNC 会话；鼠标、滚轮与键盘输入会发送到远端，远端 CutText 会自动写入本机剪贴板。"),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Button::new("remote-desktop-idle-connect")
                                .primary()
                                .h(px(34.))
                                .px(px(14.))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.connect_remote_desktop(target_id.clone(), window, cx);
                                }))
                                .label("连接远程桌面"),
                        )
                        .child(
                            Button::new("remote-desktop-idle-test")
                                .secondary()
                                .h(px(34.))
                                .px(px(12.))
                                .disabled(self.remote_desktop.busy_target_id.is_some())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.test_remote_desktop_target(target.id.clone(), cx);
                                }))
                                .label("测试连接"),
                        ),
                );
        }
        panel.test_support().into_any_element()
    }

    fn remote_desktop_session_workspace(
        &self,
        target: &RemoteDesktopTargetConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let phase_tone = remote_desktop_phase_color(&self.remote_desktop.phase);
        let focus = self.remote_desktop.focus.clone();
        let image = self.remote_desktop.frame_image.clone();
        let frame_dimensions = self.remote_desktop.frame_size;
        let bounds_slot = self.remote_desktop.bounds.clone();
        let phase_label = self.remote_desktop.phase.label();
        let connected = self.remote_desktop.phase.is_connected();
        let scale_label = if target.fit_to_window {
            "自动".to_owned()
        } else {
            format!("{}%", target.scale_percent)
        };
        let can_send_clipboard =
            connected && !target.read_only && !self.remote_desktop.clipboard_busy;
        let has_remote_clipboard = self
            .remote_desktop
            .cut_text
            .as_deref()
            .is_some_and(|text| !text.is_empty());
        let update_label = format!(
            "更新 {} · 重连 {} · 矩形 {}",
            self.remote_desktop.update_count,
            self.remote_desktop.reconnect_count,
            self.remote_desktop.last_update_rectangles
        );
        let resolution = frame_dimensions
            .map(|(width, height)| format!("{width}×{height}"))
            .unwrap_or_else(|| "等待首帧".to_owned());
        let server_name = self
            .remote_desktop
            .server_name
            .clone()
            .unwrap_or_else(|| "VNC Server".to_owned());

        let toolbar = h_flex()
            .flex_shrink_0()
            .flex_wrap()
            .items_center()
            .gap(px(5.))
            .px(px(10.))
            .py(px(8.))
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(
                Button::new("remote-desktop-fit")
                    .when(target.fit_to_window, |button| button.secondary())
                    .when(!target.fit_to_window, |button| button.ghost())
                    .h(px(27.))
                    .px(px(8.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_remote_desktop_fit(cx);
                    }))
                    .label(if target.fit_to_window {
                        "适应窗口"
                    } else {
                        "实际缩放"
                    }),
            )
            .child(
                Button::new("remote-desktop-zoom-out")
                    .ghost()
                    .h(px(27.))
                    .px(px(7.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.adjust_remote_desktop_scale(-10, cx);
                    }))
                    .child(theme::icon(IconName::ZoomOut, 13., theme::text_muted())),
            )
            .child(
                div()
                    .min_w(px(44.))
                    .text_center()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(10.))
                    .text_color(theme::text_body())
                    .child(scale_label.clone()),
            )
            .child(
                Button::new("remote-desktop-zoom-in")
                    .ghost()
                    .h(px(27.))
                    .px(px(7.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.adjust_remote_desktop_scale(10, cx);
                    }))
                    .child(theme::icon(IconName::ZoomIn, 13., theme::text_muted())),
            )
            .child(
                Button::new("remote-desktop-readonly")
                    .when(target.read_only, |button| button.secondary())
                    .when(!target.read_only, |button| button.ghost())
                    .h(px(27.))
                    .px(px(8.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_remote_desktop_read_only(cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(theme::icon(
                                if target.read_only {
                                    IconName::Lock
                                } else {
                                    IconName::LockOpen
                                },
                                12.,
                                if target.read_only {
                                    theme::violet()
                                } else {
                                    theme::text_muted()
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(if target.read_only {
                                        theme::violet()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .child(if target.read_only {
                                        "只读"
                                    } else {
                                        "可输入"
                                    }),
                            ),
                    ),
            )
            .child(
                Button::new("remote-desktop-fullscreen")
                    .ghost()
                    .h(px(27.))
                    .px(px(8.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_remote_desktop_fullscreen(window, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(theme::icon(
                                if self.remote_desktop.fullscreen {
                                    IconName::Minimize2
                                } else {
                                    IconName::Maximize2
                                },
                                12.,
                                theme::text_muted(),
                            ))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_muted())
                                    .child(if self.remote_desktop.fullscreen {
                                        "退出全屏"
                                    } else {
                                        "全屏"
                                    }),
                            ),
                    ),
            )
            .child(
                Button::new("remote-desktop-refresh")
                    .ghost()
                    .h(px(27.))
                    .px(px(8.))
                    .disabled(!connected)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.request_remote_desktop_full_update(cx);
                    }))
                    .label("刷新帧"),
            )
            .child(
                Button::new("remote-desktop-send-clipboard")
                    .ghost()
                    .h(px(27.))
                    .px(px(8.))
                    .disabled(!can_send_clipboard)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.send_remote_desktop_clipboard(cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(theme::icon(
                                IconName::ClipboardPaste,
                                12.,
                                theme::text_muted(),
                            ))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_muted())
                                    .child(if self.remote_desktop.clipboard_busy {
                                        "发送中…"
                                    } else {
                                        "发送剪贴板"
                                    }),
                            ),
                    ),
            )
            .child(
                Button::new("remote-desktop-copy-remote")
                    .ghost()
                    .h(px(27.))
                    .px(px(8.))
                    .disabled(!has_remote_clipboard)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.copy_remote_desktop_clipboard(cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(theme::icon(
                                IconName::ClipboardCopy,
                                12.,
                                theme::text_muted(),
                            ))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_muted())
                                    .child("复制远端"),
                            ),
                    ),
            )
            .child(div().flex_1())
            .child(
                Button::new("remote-desktop-disconnect")
                    .ghost()
                    .h(px(27.))
                    .px(px(8.))
                    .disabled(!self.remote_desktop.phase.is_active_transport())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.disconnect_remote_desktop(cx);
                    }))
                    .label("断开"),
            )
            .child(
                Button::new("remote-desktop-reconnect")
                    .secondary()
                    .h(px(27.))
                    .px(px(8.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.reconnect_remote_desktop(window, cx);
                    }))
                    .label("重连"),
            )
            .child(
                Button::new("remote-desktop-close")
                    .ghost()
                    .h(px(27.))
                    .px(px(8.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_remote_desktop_session(window, cx);
                    }))
                    .label("关闭"),
            );
        let mut surface = div()
            .id("remote-desktop-surface")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .rounded(px(9.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::terminal_bg())
            .on_any_mouse_down(cx.listener(|this, event, window, cx| {
                this.handle_remote_desktop_mouse_down(event, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event, _, cx| {
                    this.handle_remote_desktop_mouse_up(event, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, event, _, cx| {
                    this.handle_remote_desktop_mouse_up(event, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, event, _, cx| {
                    this.handle_remote_desktop_mouse_up(event, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event, _, cx| {
                this.handle_remote_desktop_mouse_move(event, cx);
            }))
            .on_scroll(cx.listener(|this, event, _, cx| {
                this.handle_remote_desktop_scroll(event, cx);
                cx.stop_propagation();
            }));
        if let Some(focus) = focus {
            surface = surface
                .track_focus(&focus)
                .key_context("RemoteDesktop")
                .on_key_down(cx.listener(|this, event, _, cx| {
                    this.handle_remote_desktop_key_down(event, cx);
                }))
                .on_key_up(cx.listener(|this, event, _, cx| {
                    this.handle_remote_desktop_key_up(event, cx);
                }));
        }
        if let Some(image) = image.clone() {
            let displayed = if target.fit_to_window {
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(image).size_full().object_fit(ObjectFit::Contain))
            } else if let Some((width, height)) = frame_dimensions {
                let scale = f32::from(target.scale_percent) / 100.0;
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        img(image)
                            .w(px(f32::from(width) * scale))
                            .h(px(f32::from(height) * scale))
                            .object_fit(ObjectFit::Fill),
                    )
            } else {
                div()
            };
            surface = surface.child(
                div()
                    .id("remote-desktop-frame")
                    .absolute()
                    .inset_0()
                    .child(displayed)
                    .test_support(),
            );
        }
        let bounds_for_canvas = bounds_slot;
        surface = surface.child(
            gpui::canvas(
                move |bounds, _, _| bounds_for_canvas.set(Some(bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        if !connected || image.is_none() {
            surface = surface.child(
                v_flex()
                    .id("remote-desktop-overlay")
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .bg(theme::hex(0x0B0E13CC))
                    .child(icon_tile(
                        if matches!(self.remote_desktop.phase, RemoteDesktopPhase::Failed(_)) {
                            IconName::WifiOff
                        } else {
                            IconName::MonitorPlay
                        },
                        phase_tone,
                        44.,
                    ))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child(match &self.remote_desktop.phase {
                                RemoteDesktopPhase::Connecting => "正在建立 VNC 会话…".to_owned(),
                                RemoteDesktopPhase::Reconnecting(attempt) => {
                                    format!("正在重连（第 {attempt} 次）…")
                                }
                                RemoteDesktopPhase::Disconnected => "远程桌面已断开".to_owned(),
                                RemoteDesktopPhase::Failed(_) => "远程桌面连接失败".to_owned(),
                                RemoteDesktopPhase::Closed => "远程桌面会话已关闭".to_owned(),
                                RemoteDesktopPhase::Connected => "正在解码远程帧…".to_owned(),
                                RemoteDesktopPhase::Idle => "等待连接".to_owned(),
                            }),
                    )
                    .child(
                        div()
                            .max_w(px(420.))
                            .text_center()
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child(phase_label.clone()),
                    )
                    .test_support(),
            );
        }
        let surface = surface.child(
            div()
                .id("remote-desktop-input-hint")
                .absolute()
                .left(px(8.))
                .bottom(px(8.))
                .px(px(7.))
                .py(px(3.))
                .rounded(px(5.))
                .bg(theme::hex(0x0B0E13CC))
                .text_size(px(9.))
                .text_color(theme::text_faint())
                .child(self.remote_desktop.last_input.clone().unwrap_or_else(|| {
                    if target.read_only {
                        "只读模式 · 输入已阻止".to_owned()
                    } else {
                        "点击画面后发送鼠标与键盘输入".to_owned()
                    }
                }))
                .test_support(),
        );
        let surface = surface.test_support();

        v_flex()
            .id("remote-desktop-session")
            .flex_1()
            .min_w(px(0.))
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface())
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(9.))
                    .px(px(12.))
                    .py(px(9.))
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(theme::icon(IconName::MonitorPlay, 15., phase_tone))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child(target.name.clone()),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(format!(
                                        "{}:{} · {} · {}",
                                        target.host, target.port, server_name, resolution
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(999.))
                            .bg(phase_tone.opacity(0.10))
                            .border_1()
                            .border_color(phase_tone.opacity(0.25))
                            .text_size(px(9.5))
                            .font_medium()
                            .text_color(phase_tone)
                            .child(phase_label),
                    )
                    .when_some(target.ssh_node_id.clone(), |this, node_id| {
                        this.child(remote_desktop_badge(
                            format!("SSH · {node_id}"),
                            theme::success(),
                        ))
                    }),
            )
            .child(toolbar)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(7.))
                    .p(px(9.))
                    .child(surface)
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(10.))
                            .px(px(2.))
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(update_label)
                            .child(format!(
                                "完整请求 {} · 增量请求 {}",
                                self.remote_desktop.full_update_requests,
                                self.remote_desktop.incremental_update_requests
                            ))
                            .child(format!(
                                "指针 {} · 键盘 {} · 滚轮 {}",
                                self.remote_desktop.pointer_events,
                                self.remote_desktop.key_events,
                                self.remote_desktop.wheel_events
                            ))
                            .when(self.remote_desktop.blocked_inputs > 0, |this| {
                                this.child(format!(
                                    "只读拦截 {}",
                                    self.remote_desktop.blocked_inputs
                                ))
                            })
                            .child(div().flex_1())
                            .when(self.remote_desktop.clipboard_received_count > 0, |this| {
                                this.child(format!(
                                    "远端剪贴板接收 {}",
                                    self.remote_desktop.clipboard_received_count
                                ))
                            })
                            .when(self.remote_desktop.sent_clipboard_chars > 0, |this| {
                                this.child(format!(
                                    "远端剪贴板发送 {}",
                                    self.remote_desktop.sent_clipboard_chars
                                ))
                            }),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn remote_desktop_editor_overlay(
        &self,
        editor: &RemoteDesktopEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_edit = editor.existing.is_some();
        let existing_password = editor
            .existing
            .as_ref()
            .and_then(|target| target.password.as_ref())
            .is_some();
        let ssh_node_value = editor.ssh_node.read(cx).value().trim().to_owned();
        let selected_offline = self
            .model
            .nodes
            .iter()
            .find(|node| node.id == ssh_node_value)
            .is_some_and(|node| !node.is_online());

        let mut form = v_flex()
            .id("remote-desktop-form")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(18.))
            .gap(px(12.));
        if let Some(error) = editor.error.clone() {
            form = form.child(
                div()
                    .id("remote-desktop-form-error")
                    .w_full()
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }
        form = form
            .child(super::dialogs::form_field(
                "目标名称 *",
                Input::new(&editor.name)
                    .id("remote-desktop-name")
                    .w_full(),
            ))
            .child(
                h_flex()
                    .items_end()
                    .gap(px(10.))
                    .child(
                        div().flex_1().min_w(px(0.)).child(super::dialogs::form_field(
                            "主机名或 IP *",
                            Input::new(&editor.host)
                                .id("remote-desktop-host")
                                .w_full(),
                        )),
                    )
                    .child(
                        div().w(px(120.)).flex_shrink_0().child(super::dialogs::form_field(
                            "端口 *",
                            Input::new(&editor.port)
                                .id("remote-desktop-port")
                                .w_full(),
                        )),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(theme::text_muted())
                                    .child("VNC 口令（可选，加密保存）"),
                            )
                            .child(div().flex_1())
                            .when(existing_password, |this| {
                                this.child(self.remote_desktop_editor_toggle(
                                    editor,
                                    RemoteDesktopFlag::ClearPassword,
                                    "remote-desktop-clear-password",
                                    if editor.clear_password {
                                        "将清除已保存口令"
                                    } else {
                                        "清除已保存口令"
                                    },
                                    cx,
                                ))
                            }),
                    )
                    .child(
                        Input::new(&editor.password)
                            .id("remote-desktop-password")
                            .w_full(),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child("编辑时留空保留当前口令；传统 VNC Auth 仅使用前 8 字节。口令不会显示在目标列表、日志或错误信息中。"),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(super::dialogs::form_field(
                        "SSH 隧道节点（可选）",
                        Input::new(&editor.ssh_node)
                            .id("remote-desktop-ssh-node")
                            .w_full(),
                    ))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                Button::new("remote-desktop-node-direct")
                                    .when(ssh_node_value.is_empty(), |button| button.secondary())
                                    .when(!ssh_node_value.is_empty(), |button| button.ghost())
                                    .h(px(26.))
                                    .px(px(8.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_remote_desktop_editor_ssh_node(
                                            None,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .label("直连"),
                            )
                            .children(self.model.nodes.iter().map(|node| {
                                let node_id = node.id.clone();
                                let active = ssh_node_value == node_id;
                                let status_tone = status_color(node.status);
                                let button =
                                    if active {
                                        Button::new(format!("remote-desktop-node-{node_id}"))
                                            .secondary()
                                    } else {
                                        Button::new(format!("remote-desktop-node-{node_id}"))
                                            .ghost()
                                    };
                                button
                                    .h(px(26.))
                                    .px(px(8.))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_remote_desktop_editor_ssh_node(
                                            Some(node_id.clone()),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(
                                                div()
                                                    .size(px(6.))
                                                    .rounded(px(999.))
                                                    .bg(status_tone),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .child(node.name.clone()),
                                            ),
                                    )
                                    .into_any_element()
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child("选择节点后由 runtime 解析 ProxyJump 链、固定主机密钥并建立 SSH direct-tcpip 通道；留空则直连 VNC。"),
                    )
                    .when(selected_offline, |this| {
                        this.child(notice_banner(
                            theme::warning(),
                            IconName::CircleAlert,
                            "所选 SSH 隧道节点当前离线；恢复在线前连接与测试会失败。",
                        ))
                    }),
            )
            .child(
                h_flex()
                    .items_end()
                    .gap(px(10.))
                    .child(
                        div().w(px(160.)).flex_shrink_0().child(super::dialogs::form_field(
                            "缩放比例 %",
                            Input::new(&editor.scale_percent)
                                .id("remote-desktop-scale-input")
                                .w_full(),
                        )),
                    )
                    .child(self.remote_desktop_editor_toggle(
                        editor,
                        RemoteDesktopFlag::Fit,
                        "remote-desktop-fit-preference",
                        if editor.fit_to_window {
                            "默认适应窗口"
                        } else {
                            "默认实际缩放"
                        },
                        cx,
                    ))
                    .child(self.remote_desktop_editor_toggle(
                        editor,
                        RemoteDesktopFlag::ReadOnly,
                        "remote-desktop-readonly-preference",
                        if editor.read_only {
                            "只读模式"
                        } else {
                            "允许输入"
                        },
                        cx,
                    )),
            )
            .child(notice_banner(
                theme::blue(),
                IconName::ShieldCheck,
                "目标配置（含 VNC 口令）由本地工作区 SecretCodec 加密后保存。连接测试与打开会话复用当前节点的在线门控与 known_hosts 固定策略。",
            ));

        div()
            .id("remote-desktop-dialog")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(650.))
                    .max_h(px(780.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(11.))
                            .px(px(18.))
                            .py(px(14.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(
                                if is_edit {
                                    IconName::MonitorCog
                                } else {
                                    IconName::MonitorPlay
                                },
                                theme::blue(),
                                36.,
                            ))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(if is_edit {
                                                "编辑远程桌面"
                                            } else {
                                                "新建远程桌面"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(
                                                "配置 VNC 端点、可选 SSH 隧道、只读与缩放偏好。",
                                            ),
                                    ),
                            )
                            .child(
                                Button::new("remote-desktop-close-dialog")
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_remote_desktop_editor(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted())),
                            ),
                    )
                    .child(form)
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .px(px(18.))
                            .py(px(12.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(if is_edit {
                                        "修改主机、端口、隧道或口令后，重新连接会话才会生效。"
                                    } else {
                                        "保存后可在目标卡片测试连接，再打开远程画面。"
                                    }),
                            )
                            .child(
                                Button::new("remote-desktop-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_remote_desktop_editor(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("remote-desktop-submit")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_remote_desktop_editor(cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_semibold()
                                            .text_color(theme::accent_ink())
                                            .child(if is_edit {
                                                "保存修改"
                                            } else {
                                                "创建目标"
                                            }),
                                    ),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    fn remote_desktop_editor_toggle(
        &self,
        editor: &RemoteDesktopEditor,
        flag: RemoteDesktopFlag,
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = match flag {
            RemoteDesktopFlag::ReadOnly => editor.read_only,
            RemoteDesktopFlag::Fit => editor.fit_to_window,
            RemoteDesktopFlag::ClearPassword => editor.clear_password,
        };
        div()
            .id(id)
            .h(px(32.))
            .px(px(9.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(if active {
                theme::accent().opacity(0.45)
            } else {
                theme::hairline_soft()
            })
            .bg(if active {
                theme::accent().opacity(0.08)
            } else {
                theme::surface_inset()
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_remote_desktop_editor_flag(flag, cx);
            }))
            .child(
                div()
                    .size(px(15.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(if active {
                        theme::accent()
                    } else {
                        theme::hairline()
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active, |this| {
                        this.child(theme::icon(IconName::Check, 10., theme::accent()))
                    }),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .font_medium()
                    .text_color(if active {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(label),
            )
            .test_support()
            .into_any_element()
    }
}

fn remote_desktop_phase_color(phase: &RemoteDesktopPhase) -> Hsla {
    match phase {
        RemoteDesktopPhase::Connected => theme::success(),
        RemoteDesktopPhase::Connecting | RemoteDesktopPhase::Reconnecting(_) => theme::warning(),
        RemoteDesktopPhase::Failed(_) | RemoteDesktopPhase::Closed => theme::danger(),
        RemoteDesktopPhase::Disconnected | RemoteDesktopPhase::Idle => theme::text_faint(),
    }
}

fn normalize_remote_desktop_error(message: &str) -> String {
    if message.contains("远程桌面") {
        message.to_owned()
    } else {
        format!("远程桌面连接失败: {message}")
    }
}

fn remote_desktop_badge(label: impl Into<SharedString>, tone: Hsla) -> AnyElement {
    div()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(5.))
        .bg(tone.opacity(0.10))
        .border_1()
        .border_color(tone.opacity(0.18))
        .text_size(px(9.))
        .font_medium()
        .text_color(tone)
        .child(label.into())
        .into_any_element()
}

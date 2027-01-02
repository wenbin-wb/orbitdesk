//! 本地端口转发管理对话框。

use orbit_runtime::{PortForwardInfo, RemotePortForwardInfo};
use serde_json::{Value, json};

use super::*;

const SAVED_FORWARDS_SETTING_KEY: &str = "ui.portForwards";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SavedForward {
    pub(super) id: u64,
    pub(super) node_id: String,
    pub(super) node_name: String,
    pub(super) mode: SavedForwardMode,
    pub(super) local_port: u16,
    pub(super) remote_host: String,
    pub(super) remote_port: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SavedForwardMode {
    #[default]
    Local,
    Remote,
}

impl SavedForwardMode {
    fn label(self) -> &'static str {
        match self {
            Self::Local => "本地转发",
            Self::Remote => "远程转发",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

pub(super) struct PortForwardDialog {
    pub(super) node_id: Option<String>,
    pub(super) node_name: String,
    pub(super) node_online: bool,
    pub(super) mode: SavedForwardMode,
    pub(super) local_port: Entity<InputState>,
    pub(super) remote_host: Entity<InputState>,
    pub(super) remote_port: Entity<InputState>,
    pub(super) forwards: Vec<PortForwardInfo>,
    pub(super) remote_forwards: Vec<RemotePortForwardInfo>,
    pub(super) saved: Vec<SavedForward>,
    pub(super) next_saved_id: u64,
    pub(super) error: Option<String>,
    pub(super) status: Option<String>,
    pub(super) busy: bool,
}

impl OrbitShell {
    pub(super) fn open_port_forward_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            self.model.activity = "只有已解锁的本地工作区可以管理端口转发".to_owned();
            cx.notify();
            return;
        };
        let forwards = match runtime.list_local_forwards_blocking() {
            Ok(forwards) => forwards,
            Err(error) => {
                self.model.activity = format!("读取本地端口转发失败 ({}): {error}", error.code());
                Vec::new()
            }
        };
        let remote_forwards = match runtime.list_remote_forwards_blocking() {
            Ok(forwards) => forwards,
            Err(error) => {
                self.model.activity = format!("读取远程端口转发失败 ({}): {error}", error.code());
                Vec::new()
            }
        };
        let saved = load_saved_forwards(&runtime);
        let next_saved_id = saved.iter().map(|item| item.id).max().unwrap_or(0) + 1;
        let selected = self.model.selected().cloned();
        let (node_id, node_name, node_online) = match selected {
            Some(node) => {
                let online = node.is_online();
                (Some(node.id), node.name, online)
            }
            None => (None, "未选择节点".to_owned(), false),
        };
        let local_port =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如 8080；0 = 自动分配"));
        let remote_host =
            cx.new(|cx| InputState::new(window, cx).placeholder("远端 host / 内网域名"));
        let remote_port = cx.new(|cx| InputState::new(window, cx).placeholder("例如 80"));
        local_port.update(cx, |state, cx| state.set_value("8080", window, cx));
        remote_host.update(cx, |state, cx| state.set_value("127.0.0.1", window, cx));
        remote_port.update(cx, |state, cx| state.set_value("80", window, cx));
        local_port.update(cx, |state, cx| state.focus(window, cx));
        self.command_palette = None;
        self.proxy_dialog = None;
        self.backup_dialog = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.forward_dialog = Some(PortForwardDialog {
            node_id,
            node_name,
            node_online,
            mode: SavedForwardMode::Local,
            local_port,
            remote_host,
            remote_port,
            forwards,
            remote_forwards,
            saved,
            next_saved_id,
            error: None,
            status: None,
            busy: false,
        });
        cx.notify();
    }

    pub(super) fn close_port_forward_dialog(&mut self, cx: &mut Context<Self>) {
        if self
            .forward_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.busy)
        {
            return;
        }
        self.forward_dialog = None;
        cx.notify();
    }

    pub(super) fn set_forward_mode(&mut self, mode: SavedForwardMode, cx: &mut Context<Self>) {
        if let Some(dialog) = self.forward_dialog.as_mut() {
            if dialog.busy || dialog.mode == mode {
                return;
            }
            dialog.mode = mode;
            dialog.error = None;
            dialog.status = None;
        }
        cx.notify();
    }

    pub(super) fn submit_local_forward(&mut self, cx: &mut Context<Self>) {
        if self
            .forward_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.mode == SavedForwardMode::Remote)
        {
            self.submit_remote_forward(cx);
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.forward_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let Some(node_id) = dialog.node_id.clone() else {
            self.set_forward_dialog_error("请先选择一个在线节点".to_owned(), cx);
            return;
        };
        if !dialog.node_online {
            self.set_forward_dialog_error("当前节点离线，无法启动端口转发".to_owned(), cx);
            return;
        }
        let node_name = dialog.node_name.clone();
        let mut saved = dialog.saved.clone();
        let mut next_saved_id = dialog.next_saved_id;
        let local_port = dialog.local_port.read(cx).value().trim().to_owned();
        let remote_host = dialog.remote_host.read(cx).value().trim().to_owned();
        let remote_port = dialog.remote_port.read(cx).value().trim().to_owned();
        let local_port = match local_port.parse::<u16>() {
            Ok(port) => port,
            _ => {
                self.set_forward_dialog_error(
                    "本地端口必须在 0–65535 之间（0 表示自动分配）".to_owned(),
                    cx,
                );
                return;
            }
        };
        let remote_port = match remote_port.parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => {
                self.set_forward_dialog_error("远端端口必须在 1–65535 之间".to_owned(), cx);
                return;
            }
        };
        if remote_host.is_empty() {
            self.set_forward_dialog_error("请输入远端主机或内网域名".to_owned(), cx);
            return;
        }
        if !saved.iter().any(|item| {
            item.node_id == node_id
                && item.local_port == local_port
                && item.remote_host == remote_host
                && item.remote_port == remote_port
        }) {
            saved.push(SavedForward {
                id: next_saved_id,
                node_id: node_id.clone(),
                node_name,
                mode: SavedForwardMode::Local,
                local_port,
                remote_host: remote_host.clone(),
                remote_port,
            });
            next_saved_id += 1;
        }
        if let Err(error) = save_saved_forwards(&runtime, &saved) {
            self.set_forward_dialog_error(format!("保存端口转发规则失败：{error}"), cx);
            return;
        }
        if let Some(dialog) = self.forward_dialog.as_mut() {
            dialog.saved = saved;
            dialog.next_saved_id = next_saved_id;
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some(if local_port == 0 {
                format!("正在分配空闲本地端口 → {remote_host}:{remote_port}…")
            } else {
                format!("正在启动 127.0.0.1:{local_port} → {remote_host}:{remote_port}…")
            });
        }
        let task = cx.background_executor().spawn(async move {
            let started = runtime.start_local_forward_blocking(
                &node_id,
                local_port,
                &remote_host,
                remote_port,
            );
            let forwards = runtime.list_local_forwards_blocking();
            (started, forwards)
        });
        cx.spawn(async move |this, cx| {
            let (result, forwards) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_start_local_forward(result, forwards, cx);
            });
        })
        .detach();
    }

    pub(super) fn submit_remote_forward(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.forward_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let Some(node_id) = dialog.node_id.clone() else {
            self.set_forward_dialog_error("请先选择一个在线节点".to_owned(), cx);
            return;
        };
        if !dialog.node_online {
            self.set_forward_dialog_error("当前节点离线，无法启动远程端口转发".to_owned(), cx);
            return;
        }
        let node_name = dialog.node_name.clone();
        let mut saved = dialog.saved.clone();
        let mut next_saved_id = dialog.next_saved_id;
        let bind_port = dialog.local_port.read(cx).value().trim().to_owned();
        let local_host = dialog.remote_host.read(cx).value().trim().to_owned();
        let local_port = dialog.remote_port.read(cx).value().trim().to_owned();
        let bind_port = match bind_port.parse::<u16>() {
            Ok(port) => port,
            _ => {
                self.set_forward_dialog_error(
                    "远端监听端口必须在 0–65535 之间（0 表示自动分配）".to_owned(),
                    cx,
                );
                return;
            }
        };
        let local_port = match local_port.parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => {
                self.set_forward_dialog_error("本机目标端口必须在 1–65535 之间".to_owned(), cx);
                return;
            }
        };
        if local_host.is_empty() {
            self.set_forward_dialog_error("请输入本机目标地址".to_owned(), cx);
            return;
        }
        let normalized_local_host = local_host.trim().to_ascii_lowercase();
        if !matches!(
            normalized_local_host.as_str(),
            "127.0.0.1" | "localhost" | "::1" | "[::1]"
        ) {
            self.set_forward_dialog_error(
                "远程转发的本机目标只能是回环地址（127.0.0.1 / ::1）".to_owned(),
                cx,
            );
            return;
        }
        if !saved.iter().any(|item| {
            item.mode == SavedForwardMode::Remote
                && item.node_id == node_id
                && item.local_port == bind_port
                && item.remote_host.eq_ignore_ascii_case(&local_host)
                && item.remote_port == local_port
        }) {
            saved.push(SavedForward {
                id: next_saved_id,
                node_id: node_id.clone(),
                node_name,
                mode: SavedForwardMode::Remote,
                local_port: bind_port,
                remote_host: local_host.clone(),
                remote_port: local_port,
            });
            next_saved_id += 1;
        }
        if let Err(error) = save_saved_forwards(&runtime, &saved) {
            self.set_forward_dialog_error(format!("保存端口转发规则失败：{error}"), cx);
            return;
        }
        if let Some(dialog) = self.forward_dialog.as_mut() {
            dialog.saved = saved;
            dialog.next_saved_id = next_saved_id;
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some(if bind_port == 0 {
                format!("正在远端分配空闲回环端口 → 本机 {local_host}:{local_port}…")
            } else {
                format!("正在远端监听 127.0.0.1:{bind_port} → 本机 {local_host}:{local_port}…")
            });
        }
        let task = cx.background_executor().spawn(async move {
            let started = runtime.start_remote_forward_blocking(
                &node_id,
                "127.0.0.1",
                bind_port,
                &local_host,
                local_port,
            );
            let forwards = runtime.list_local_forwards_blocking();
            let remote_forwards = runtime.list_remote_forwards_blocking();
            (started, forwards, remote_forwards)
        });
        cx.spawn(async move |this, cx| {
            let (result, forwards, remote_forwards) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_start_remote_forward(result, forwards, remote_forwards, cx);
            });
        })
        .detach();
    }

    fn finish_start_remote_forward(
        &mut self,
        result: Result<RemotePortForwardInfo, RuntimeError>,
        forwards: Result<Vec<PortForwardInfo>, RuntimeError>,
        remote_forwards: Result<Vec<RemotePortForwardInfo>, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.forward_dialog.as_mut() else {
            return;
        };
        dialog.busy = false;
        match forwards {
            Ok(forwards) => dialog.forwards = forwards,
            Err(error) => {
                dialog.error = Some(format!("读取转发列表失败 ({}): {error}", error.code()));
            }
        }
        match remote_forwards {
            Ok(remote_forwards) => dialog.remote_forwards = remote_forwards,
            Err(error) => {
                dialog.error = Some(format!("读取远程转发列表失败 ({}): {error}", error.code()));
            }
        }
        match result {
            Ok(info) => {
                let message = format!(
                    "已启动远程端口转发 · 远端 {}:{} → 本机 {}:{}",
                    info.bind_host, info.bind_port, info.local_host, info.local_port
                );
                dialog.error = None;
                dialog.status = Some(message.clone());
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("启动远程端口转发失败 ({}): {error}", error.code());
                dialog.error = Some(message.clone());
                dialog.status = None;
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    fn finish_start_local_forward(
        &mut self,
        result: Result<PortForwardInfo, RuntimeError>,
        forwards: Result<Vec<PortForwardInfo>, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.forward_dialog.as_mut() else {
            return;
        };
        dialog.busy = false;
        match forwards {
            Ok(forwards) => dialog.forwards = forwards,
            Err(error) => {
                dialog.error = Some(format!("读取转发列表失败 ({}): {error}", error.code()));
            }
        }
        match result {
            Ok(info) => {
                let message = format!(
                    "已启动端口转发 · {} → {}:{}",
                    info.local_address, info.remote_host, info.remote_port
                );
                dialog.error = None;
                dialog.status = Some(message.clone());
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("启动端口转发失败 ({}): {error}", error.code());
                dialog.error = Some(message.clone());
                dialog.status = None;
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    pub(super) fn start_saved_forward(&mut self, saved_id: u64, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.forward_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let Some(saved) = dialog
            .saved
            .iter()
            .find(|item| item.id == saved_id)
            .cloned()
        else {
            self.set_forward_dialog_error("已保存的端口转发规则不存在".to_owned(), cx);
            return;
        };
        if let Some(dialog) = self.forward_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some(if saved.mode == SavedForwardMode::Remote {
                if saved.local_port == 0 {
                    format!(
                        "正在为已保存远程规则分配远端端口 → 本机 {}:{}…",
                        saved.remote_host, saved.remote_port
                    )
                } else {
                    format!(
                        "正在启动已保存远程规则 远端 127.0.0.1:{} → 本机 {}:{}…",
                        saved.local_port, saved.remote_host, saved.remote_port
                    )
                }
            } else if saved.local_port == 0 {
                format!(
                    "正在为已保存规则分配本地端口 → {}:{}…",
                    saved.remote_host, saved.remote_port
                )
            } else {
                format!(
                    "正在启动已保存规则 127.0.0.1:{} → {}:{}…",
                    saved.local_port, saved.remote_host, saved.remote_port
                )
            });
        }
        let task = cx.background_executor().spawn(async move {
            let started = match saved.mode {
                SavedForwardMode::Local => runtime
                    .start_local_forward_blocking(
                        &saved.node_id,
                        saved.local_port,
                        &saved.remote_host,
                        saved.remote_port,
                    )
                    .map(|info| {
                        format!(
                            "已启动端口转发 · {} → {}:{}",
                            info.local_address, info.remote_host, info.remote_port
                        )
                    }),
                SavedForwardMode::Remote => runtime
                    .start_remote_forward_blocking(
                        &saved.node_id,
                        "127.0.0.1",
                        saved.local_port,
                        &saved.remote_host,
                        saved.remote_port,
                    )
                    .map(|info| {
                        format!(
                            "已启动远程端口转发 · 远端 {}:{} → 本机 {}:{}",
                            info.bind_host, info.bind_port, info.local_host, info.local_port
                        )
                    }),
            };
            let forwards = runtime.list_local_forwards_blocking();
            let remote_forwards = runtime.list_remote_forwards_blocking();
            (started, forwards, remote_forwards)
        });
        cx.spawn(async move |this, cx| {
            let (result, forwards, remote_forwards) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_start_saved_forward(result, forwards, remote_forwards, cx);
            });
        })
        .detach();
    }

    fn finish_start_saved_forward(
        &mut self,
        result: Result<String, RuntimeError>,
        forwards: Result<Vec<PortForwardInfo>, RuntimeError>,
        remote_forwards: Result<Vec<RemotePortForwardInfo>, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.forward_dialog.as_mut() else {
            return;
        };
        dialog.busy = false;
        match forwards {
            Ok(forwards) => dialog.forwards = forwards,
            Err(error) => {
                dialog.error = Some(format!("读取转发列表失败 ({}): {error}", error.code()));
            }
        }
        match remote_forwards {
            Ok(remote_forwards) => dialog.remote_forwards = remote_forwards,
            Err(error) => {
                dialog.error = Some(format!("读取远程转发列表失败 ({}): {error}", error.code()));
            }
        }
        match result {
            Ok(message) => {
                dialog.error = None;
                dialog.status = Some(message.clone());
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("启动端口转发失败 ({}): {error}", error.code());
                dialog.error = Some(message.clone());
                dialog.status = None;
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    pub(super) fn delete_saved_forward(&mut self, saved_id: u64, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.forward_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let original = dialog.saved.clone();
        let mut updated = original.clone();
        updated.retain(|item| item.id != saved_id);
        if updated.len() == original.len() {
            return;
        }
        match save_saved_forwards(&runtime, &updated) {
            Ok(()) => {
                if let Some(dialog) = self.forward_dialog.as_mut() {
                    dialog.saved = updated;
                    dialog.error = None;
                    dialog.status = Some("已删除保存的端口转发规则".to_owned());
                }
                self.model.activity = "已删除保存的端口转发规则".to_owned();
            }
            Err(error) => {
                if let Some(dialog) = self.forward_dialog.as_mut() {
                    dialog.error = Some(format!("删除端口转发规则失败：{error}"));
                    dialog.status = None;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn stop_local_forward(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.forward_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        if let Some(dialog) = self.forward_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some("正在停止端口转发…".to_owned());
        }
        let task = cx.background_executor().spawn(async move {
            let stopped = runtime.stop_local_forward_blocking(id);
            let forwards = runtime.list_local_forwards_blocking();
            let remote_forwards = runtime.list_remote_forwards_blocking();
            (stopped, forwards, remote_forwards)
        });
        cx.spawn(async move |this, cx| {
            let (result, forwards, remote_forwards) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_stop_local_forward(result, forwards, remote_forwards, cx);
            });
        })
        .detach();
    }

    fn finish_stop_local_forward(
        &mut self,
        result: Result<bool, RuntimeError>,
        forwards: Result<Vec<PortForwardInfo>, RuntimeError>,
        remote_forwards: Result<Vec<RemotePortForwardInfo>, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.forward_dialog.as_mut() else {
            return;
        };
        dialog.busy = false;
        match forwards {
            Ok(forwards) => dialog.forwards = forwards,
            Err(error) => {
                dialog.error = Some(format!("读取转发列表失败 ({}): {error}", error.code()));
            }
        }
        match remote_forwards {
            Ok(remote_forwards) => dialog.remote_forwards = remote_forwards,
            Err(error) => {
                dialog.error = Some(format!("读取远程转发列表失败 ({}): {error}", error.code()));
            }
        }
        match result {
            Ok(true) => {
                dialog.error = None;
                dialog.status = Some("已停止端口转发并释放监听与 SSH 连接".to_owned());
            }
            Ok(false) => {
                dialog.error = Some("端口转发已不存在".to_owned());
                dialog.status = None;
            }
            Err(error) => {
                let message = format!("停止端口转发失败 ({}): {error}", error.code());
                dialog.error = Some(message);
                dialog.status = None;
            }
        }
        self.model.activity = dialog
            .error
            .clone()
            .or_else(|| dialog.status.clone())
            .unwrap_or_default();
        cx.notify();
    }

    fn set_forward_dialog_error(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(dialog) = self.forward_dialog.as_mut() {
            dialog.error = Some(message.clone());
            dialog.status = None;
        }
        self.model.activity = message;
        cx.notify();
    }

    pub(super) fn forward_dialog_overlay(
        &self,
        dialog: &PortForwardDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_start = dialog.node_online && dialog.node_id.is_some() && !dialog.busy;
        let forward_rows = if dialog.forwards.is_empty() && dialog.remote_forwards.is_empty() {
            div()
                .py(px(14.))
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child("当前没有活动的端口转发")
                .into_any_element()
        } else {
            let mut rows = Vec::new();
            for info in &dialog.forwards {
                let forward_id = info.id;
                rows.push(
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(7.))
                        .bg(theme::surface_raised())
                        .px(px(9.))
                        .py(px(7.))
                        .child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(theme::accent().opacity(0.12))
                                .text_size(px(9.))
                                .text_color(theme::accent())
                                .child("本地"),
                        )
                        .child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(10.5))
                                .text_color(theme::success())
                                .child(format!("127.0.0.1:{}", info.local_address.port())),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme::text_faint())
                                .child("→"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(10.5))
                                .text_color(theme::text_body())
                                .child(format!("{}:{}", info.remote_host, info.remote_port)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(info.node_name.clone()),
                        )
                        .child(
                            Button::new(format!("forward-stop-{}", info.id))
                                .ghost()
                                .h(px(24.))
                                .px(px(7.))
                                .rounded(px(5.))
                                .disabled(dialog.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.stop_local_forward(forward_id, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme::danger())
                                        .child("停止"),
                                ),
                        )
                        .into_any_element(),
                );
            }
            for info in &dialog.remote_forwards {
                let forward_id = info.id;
                rows.push(
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(7.))
                        .bg(theme::surface_raised())
                        .px(px(9.))
                        .py(px(7.))
                        .child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(theme::violet().opacity(0.12))
                                .text_size(px(9.))
                                .text_color(theme::violet())
                                .child("远程"),
                        )
                        .child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(10.5))
                                .text_color(theme::success())
                                .child(format!("远端 {}:{}", info.bind_host, info.bind_port)),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme::text_faint())
                                .child("→"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(10.5))
                                .text_color(theme::text_body())
                                .child(format!("本机 {}:{}", info.local_host, info.local_port)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(info.node_name.clone()),
                        )
                        .child(
                            Button::new(format!("forward-stop-{}", info.id))
                                .ghost()
                                .h(px(24.))
                                .px(px(7.))
                                .rounded(px(5.))
                                .disabled(dialog.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.stop_local_forward(forward_id, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme::danger())
                                        .child("停止"),
                                ),
                        )
                        .into_any_element(),
                );
            }
            v_flex()
                .id("forward-list")
                .w_full()
                .gap(px(6.))
                .children(rows)
                .into_any_element()
        };
        let saved_rows = if dialog.saved.is_empty() {
            div()
                .py(px(8.))
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child("尚无已保存规则；启动一次转发后会自动保存，重启后可再次启动")
                .into_any_element()
        } else {
            v_flex()
                .id("saved-forward-list")
                .w_full()
                .gap(px(6.))
                .children(dialog.saved.iter().map(|saved| {
                    let saved_id = saved.id;
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(7.))
                        .bg(theme::surface_raised())
                        .px(px(9.))
                        .py(px(7.))
                        .child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(if saved.mode == SavedForwardMode::Remote {
                                    theme::violet().opacity(0.12)
                                } else {
                                    theme::accent().opacity(0.12)
                                })
                                .text_size(px(9.))
                                .text_color(if saved.mode == SavedForwardMode::Remote {
                                    theme::violet()
                                } else {
                                    theme::accent()
                                })
                                .child(saved.mode.label()),
                        )
                        .child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(10.5))
                                .text_color(theme::text_body())
                                .child(if saved.mode == SavedForwardMode::Remote {
                                    format!("远端 127.0.0.1:{}", saved.local_port)
                                } else {
                                    format!("127.0.0.1:{}", saved.local_port)
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme::text_faint())
                                .child("→"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(10.5))
                                .text_color(theme::text_body())
                                .child(if saved.mode == SavedForwardMode::Remote {
                                    format!("本机 {}:{}", saved.remote_host, saved.remote_port)
                                } else {
                                    format!("{}:{}", saved.remote_host, saved.remote_port)
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(saved.node_name.clone()),
                        )
                        .child(
                            Button::new(format!("forward-saved-start-{saved_id}"))
                                .secondary()
                                .h(px(24.))
                                .px(px(7.))
                                .rounded(px(5.))
                                .disabled(dialog.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.start_saved_forward(saved_id, cx);
                                }))
                                .label("启动"),
                        )
                        .child(
                            Button::new(format!("forward-saved-delete-{saved_id}"))
                                .ghost()
                                .h(px(24.))
                                .px(px(7.))
                                .rounded(px(5.))
                                .disabled(dialog.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_saved_forward(saved_id, cx);
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme::danger())
                                        .child("删除"),
                                ),
                        )
                        .into_any_element()
                }))
                .into_any_element()
        };

        div()
            .id("forward-dialog")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(640.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .px(px(18.))
                            .py(px(16.))
                            .gap(px(11.))
                            .items_center()
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(IconName::Network, theme::accent(), 36.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("端口转发"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(format!(
                                                "当前节点 · {} · 本地/远程转发均仅监听回环地址",
                                                dialog.node_name
                                            )),
                                    ),
                            )
                            .child(
                                Button::new("forward-close")
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(7.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_port_forward_dialog(cx);
                                    }))
                                    .child(theme::icon(
                                        IconName::X,
                                        14.,
                                        theme::text_muted(),
                                    )),
                            ),
                    )
                    .child(
                        v_flex()
                            .p(px(18.))
                            .gap(px(14.))
                            .child(
                                v_flex()
                                    .gap(px(7.))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_medium()
                                            .text_color(theme::text_muted())
                                            .child("活动转发"),
                                    )
                                    .child(forward_rows),
                            )
                            .child(
                                v_flex()
                                    .gap(px(7.))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_medium()
                                            .text_color(theme::text_muted())
                                            .child("已保存规则"),
                                    )
                                    .child(saved_rows),
                            )
                            .child(
                                v_flex()
                                    .gap(px(8.))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .font_medium()
                                                    .text_color(theme::text_muted())
                                                    .child("新建转发"),
                                            )
                                            .child(div().flex_1())
                                            .child(
                                                Button::new("forward-mode-local")
                                                    .secondary()
                                                    .h(px(25.))
                                                    .px(px(8.))
                                                    .rounded(px(5.))
                                                    .disabled(
                                                        dialog.busy
                                                            || dialog.mode
                                                                == SavedForwardMode::Local,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.set_forward_mode(
                                                            SavedForwardMode::Local,
                                                            cx,
                                                        );
                                                    }))
                                                    .label("本地"),
                                            )
                                            .child(
                                                Button::new("forward-mode-remote")
                                                    .secondary()
                                                    .h(px(25.))
                                                    .px(px(8.))
                                                    .rounded(px(5.))
                                                    .disabled(
                                                        dialog.busy
                                                            || dialog.mode
                                                                == SavedForwardMode::Remote,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.set_forward_mode(
                                                            SavedForwardMode::Remote,
                                                            cx,
                                                        );
                                                    }))
                                                    .label("远程"),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(8.))
                                            .items_center()
                                            .child(
                                                Input::new(&dialog.local_port)
                                                    .id("forward-local-port")
                                                    .w(px(110.)),
                                            )
                                            .child(
                                                Input::new(&dialog.remote_host)
                                                    .id("forward-remote-host")
                                                    .flex_1(),
                                            )
                                            .child(
                                                Input::new(&dialog.remote_port)
                                                    .id("forward-remote-port")
                                                    .w(px(110.)),
                                            )
                                            .child(
                                                Button::new("forward-submit")
                                                    .primary()
                                                    .h(px(32.))
                                                    .px(px(12.))
                                                    .rounded(px(8.))
                                                    .disabled(!can_start)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.submit_local_forward(cx);
                                                    }))
                                                    .child(
                                                        div()
                                                            .text_size(px(11.))
                                                            .font_semibold()
                                                            .text_color(theme::accent_ink())
                                                            .child("启动"),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(theme::text_faint())
                                            .child(if dialog.mode == SavedForwardMode::Remote {
                                                "远程格式：远端监听端口（0 自动分配） · 本机回环目标（127.0.0.1） · 本机目标端口；远端监听 127.0.0.1，停止或锁定工作区会释放监听与 SSH 连接。"
                                            } else {
                                                "本地格式：本地监听端口（0 自动分配） · 远端主机 · 远端端口；停止或锁定工作区会释放监听与 SSH 连接。"
                                            }),
                                    ),
                            )
                            .when_some(dialog.status.clone(), |this, status| {
                                this.child(
                                    div()
                                        .id("forward-status")
                                        .w_full()
                                        .child(notice_banner(
                                            theme::success(),
                                            IconName::ShieldCheck,
                                            status,
                                        ))
                                        .test_support(),
                                )
                            })
                            .when_some(dialog.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .id("forward-error")
                                        .w_full()
                                        .child(notice_banner(
                                            theme::danger(),
                                            IconName::CircleAlert,
                                            error,
                                        ))
                                        .test_support(),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .px(px(18.))
                            .py(px(12.))
                            .justify_end()
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                Button::new("forward-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_port_forward_dialog(cx);
                                    }))
                                    .label("关闭"),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

fn load_saved_forwards(runtime: &NativeRuntime) -> Vec<SavedForward> {
    runtime
        .settings_blocking()
        .ok()
        .and_then(|settings| settings.extra.get(SAVED_FORWARDS_SETTING_KEY).cloned())
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_u64()?;
                    let node_id = item.get("nodeId")?.as_str()?.trim().to_owned();
                    let remote_host = item.get("remoteHost")?.as_str()?.trim().to_owned();
                    let mode = if item.get("mode").and_then(Value::as_str) == Some("remote") {
                        SavedForwardMode::Remote
                    } else {
                        SavedForwardMode::Local
                    };
                    let local_port = item
                        .get("localPort")
                        .and_then(Value::as_u64)
                        .and_then(|port| u16::try_from(port).ok())?;
                    let remote_port = item
                        .get("remotePort")
                        .and_then(Value::as_u64)
                        .and_then(|port| u16::try_from(port).ok())?;
                    if node_id.is_empty() || remote_host.is_empty() || remote_port == 0 {
                        return None;
                    }
                    let node_name = item
                        .get("nodeName")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&node_id)
                        .to_owned();
                    Some(SavedForward {
                        id,
                        node_id,
                        node_name,
                        mode,
                        local_port,
                        remote_host,
                        remote_port,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn save_saved_forwards(runtime: &NativeRuntime, saved: &[SavedForward]) -> Result<(), String> {
    let value = json!(
        saved
            .iter()
            .map(|item| json!({
                "id": item.id,
                "nodeId": item.node_id,
                "nodeName": item.node_name,
                "mode": item.mode.as_str(),
                "localPort": item.local_port,
                "remoteHost": item.remote_host,
                "remotePort": item.remote_port,
            }))
            .collect::<Vec<_>>()
    );
    runtime
        .update_settings_blocking(move |settings| {
            if settings.extra.get(SAVED_FORWARDS_SETTING_KEY) != Some(&value) {
                settings
                    .extra
                    .insert(SAVED_FORWARDS_SETTING_KEY.to_owned(), value.clone());
            }
        })
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        SAVED_FORWARDS_SETTING_KEY, SavedForward, SavedForwardMode, load_saved_forwards,
        save_saved_forwards,
    };
    use orbit_runtime::{NativeRuntime, RuntimePaths};
    use serde_json::json;

    #[test]
    fn saved_forwards_round_trip_modes_and_default_legacy_entries_to_local() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let saved = vec![
            SavedForward {
                id: 1,
                node_id: "node-a".to_owned(),
                node_name: "A".to_owned(),
                mode: SavedForwardMode::Local,
                local_port: 8080,
                remote_host: "127.0.0.1".to_owned(),
                remote_port: 80,
            },
            SavedForward {
                id: 2,
                node_id: "node-b".to_owned(),
                node_name: "B".to_owned(),
                mode: SavedForwardMode::Remote,
                local_port: 0,
                remote_host: "127.0.0.1".to_owned(),
                remote_port: 5432,
            },
        ];
        save_saved_forwards(&runtime, &saved).expect("save");
        assert_eq!(load_saved_forwards(&runtime), saved);

        runtime
            .update_settings_blocking(|settings| {
                settings.extra.insert(
                    SAVED_FORWARDS_SETTING_KEY.to_owned(),
                    json!([{
                        "id": 7,
                        "nodeId": "legacy-node",
                        "nodeName": "Legacy",
                        "localPort": 9000,
                        "remoteHost": "internal.example",
                        "remotePort": 443
                    }]),
                );
            })
            .expect("write legacy");
        let loaded = load_saved_forwards(&runtime);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].mode, SavedForwardMode::Local);
        assert_eq!(loaded[0].local_port, 9000);
        assert_eq!(loaded[0].remote_host, "internal.example");
    }
}

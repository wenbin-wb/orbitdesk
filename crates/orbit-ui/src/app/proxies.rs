//! 用户可管理的本地 SOCKS5/HTTP CONNECT 与远程 SOCKS 代理对话框。

use orbit_runtime::{LocalProxyInfo, RemoteSocksInfo};
use serde_json::{Value, json};

use super::*;

const SAVED_PROXIES_SETTING_KEY: &str = "ui.managedProxies";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SavedProxy {
    pub(super) id: u64,
    pub(super) node_id: String,
    pub(super) node_name: String,
    pub(super) mode: ProxyMode,
    pub(super) port: u16,
    pub(super) bind_host: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ProxyMode {
    #[default]
    Local,
    Remote,
}

impl ProxyMode {
    const fn label(self) -> &'static str {
        match self {
            Self::Local => "本地代理",
            Self::Remote => "远程 SOCKS",
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote-socks",
        }
    }
}

pub(super) struct ProxyDialog {
    pub(super) node_id: Option<String>,
    pub(super) node_name: String,
    pub(super) node_online: bool,
    pub(super) mode: ProxyMode,
    pub(super) port: Entity<InputState>,
    pub(super) bind_host: Entity<InputState>,
    pub(super) local_proxies: Vec<LocalProxyInfo>,
    pub(super) remote_socks: Vec<RemoteSocksInfo>,
    pub(super) saved: Vec<SavedProxy>,
    pub(super) next_saved_id: u64,
    pub(super) error: Option<String>,
    pub(super) status: Option<String>,
    pub(super) busy: bool,
}

impl OrbitShell {
    pub(super) fn open_proxy_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            self.model.activity = "只有已解锁的本地工作区可以管理 SOCKS/HTTP 代理".to_owned();
            cx.notify();
            return;
        };
        let local_proxies = runtime.list_local_proxies_blocking().unwrap_or_default();
        let remote_socks = runtime.list_remote_socks_blocking().unwrap_or_default();
        let saved = load_saved_proxies(&runtime);
        let next_saved_id = saved.iter().map(|item| item.id).max().unwrap_or(0) + 1;
        let selected = self.model.selected().cloned();
        let (node_id, node_name, node_online) = match selected {
            Some(node) => {
                let online = node.is_online();
                (Some(node.id), node.name, online)
            }
            None => (None, "未选择节点".to_owned(), false),
        };
        let port = cx.new(|cx| {
            InputState::new(window, cx).placeholder("本地端口或远端监听端口；0 = 自动分配")
        });
        let bind_host = cx.new(|cx| InputState::new(window, cx).placeholder("远端回环监听地址"));
        port.update(cx, |state, cx| state.set_value("1080", window, cx));
        bind_host.update(cx, |state, cx| state.set_value("127.0.0.1", window, cx));
        port.update(cx, |state, cx| state.focus(window, cx));
        self.command_palette = None;
        self.forward_dialog = None;
        self.backup_dialog = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.proxy_dialog = Some(ProxyDialog {
            node_id,
            node_name,
            node_online,
            mode: ProxyMode::Local,
            port,
            bind_host,
            local_proxies,
            remote_socks,
            saved,
            next_saved_id,
            error: None,
            status: None,
            busy: false,
        });
        cx.notify();
    }

    pub(super) fn close_proxy_dialog(&mut self, cx: &mut Context<Self>) {
        if self.proxy_dialog.as_ref().is_some_and(|dialog| dialog.busy) {
            return;
        }
        self.proxy_dialog = None;
        cx.notify();
    }

    pub(super) fn set_proxy_mode(&mut self, mode: ProxyMode, cx: &mut Context<Self>) {
        if let Some(dialog) = self.proxy_dialog.as_mut() {
            if dialog.busy || dialog.mode == mode {
                return;
            }
            dialog.mode = mode;
            dialog.error = None;
            dialog.status = None;
        }
        cx.notify();
    }

    pub(super) fn submit_proxy(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.proxy_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let Some(node_id) = dialog.node_id.clone() else {
            self.set_proxy_dialog_error("请先选择一个在线节点".to_owned(), cx);
            return;
        };
        if !dialog.node_online {
            self.set_proxy_dialog_error("当前节点离线，无法启动网络代理".to_owned(), cx);
            return;
        }
        let port = match dialog.port.read(cx).value().trim().parse::<u16>() {
            Ok(port) => port,
            Err(_) => {
                self.set_proxy_dialog_error(
                    "端口必须在 0–65535 之间（0 表示自动分配）".to_owned(),
                    cx,
                );
                return;
            }
        };
        let bind_host = if dialog.mode == ProxyMode::Remote {
            dialog.bind_host.read(cx).value().trim().to_owned()
        } else {
            String::new()
        };
        if dialog.mode == ProxyMode::Remote
            && !matches!(
                bind_host.to_ascii_lowercase().as_str(),
                "127.0.0.1" | "localhost" | "::1" | "[::1]"
            )
        {
            self.set_proxy_dialog_error(
                "远程 SOCKS 只能监听远端回环地址（127.0.0.1 / ::1）".to_owned(),
                cx,
            );
            return;
        }
        let node_name = dialog.node_name.clone();
        let mode = dialog.mode;
        let mut saved = dialog.saved.clone();
        let mut next_saved_id = dialog.next_saved_id;
        if !saved.iter().any(|item| {
            item.mode == mode
                && item.node_id == node_id
                && item.port == port
                && (mode == ProxyMode::Local || item.bind_host.eq_ignore_ascii_case(&bind_host))
        }) {
            saved.push(SavedProxy {
                id: next_saved_id,
                node_id: node_id.clone(),
                node_name,
                mode,
                port,
                bind_host: if mode == ProxyMode::Remote {
                    normalize_proxy_loopback(&bind_host)
                } else {
                    String::new()
                },
            });
            next_saved_id += 1;
        }
        if let Err(error) = save_saved_proxies(&runtime, &saved) {
            self.set_proxy_dialog_error(format!("保存代理规则失败：{error}"), cx);
            return;
        }
        if let Some(dialog) = self.proxy_dialog.as_mut() {
            dialog.saved = saved;
            dialog.next_saved_id = next_saved_id;
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some(match mode {
                ProxyMode::Local if port == 0 => {
                    "正在分配本机回环端口并启动 SOCKS5/HTTP 代理…".to_owned()
                }
                ProxyMode::Local => format!("正在启动 127.0.0.1:{port} SOCKS5/HTTP 代理…"),
                ProxyMode::Remote if port == 0 => {
                    "正在分配远端回环端口并启动远程 SOCKS…".to_owned()
                }
                ProxyMode::Remote => {
                    format!("正在启动远端 {bind_host}:{port} SOCKS…")
                }
            });
        }
        let task = cx.background_executor().spawn(async move {
            let result = match mode {
                ProxyMode::Local => {
                    runtime
                        .start_local_proxy_blocking(&node_id, port)
                        .map(|info| {
                            format!(
                                "已启动本地代理 · {}（SOCKS5 + HTTP CONNECT）",
                                info.local_address
                            )
                        })
                }
                ProxyMode::Remote => runtime
                    .start_remote_socks_blocking(&node_id, &bind_host, port)
                    .map(|info| {
                        format!(
                            "已启动远程 SOCKS · 远端 {}:{}",
                            info.bind_host, info.bind_port
                        )
                    }),
            };
            let local = runtime.list_local_proxies_blocking();
            let remote = runtime.list_remote_socks_blocking();
            (result, local, remote)
        });
        cx.spawn(async move |this, cx| {
            let (result, local, remote) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_start_proxy(result, local, remote, cx);
            });
        })
        .detach();
    }

    fn finish_start_proxy(
        &mut self,
        result: Result<String, RuntimeError>,
        local: Result<Vec<LocalProxyInfo>, RuntimeError>,
        remote: Result<Vec<RemoteSocksInfo>, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.proxy_dialog.as_mut() else {
            return;
        };
        dialog.busy = false;
        match local {
            Ok(local) => dialog.local_proxies = local,
            Err(error) => {
                dialog.error = Some(format!("读取本地代理列表失败 ({}): {error}", error.code()));
            }
        }
        match remote {
            Ok(remote) => dialog.remote_socks = remote,
            Err(error) => {
                dialog.error = Some(format!(
                    "读取远程 SOCKS 列表失败 ({}): {error}",
                    error.code()
                ));
            }
        }
        match result {
            Ok(message) => {
                dialog.error = None;
                dialog.status = Some(message.clone());
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("启动代理失败 ({}): {error}", error.code());
                dialog.error = Some(message.clone());
                dialog.status = None;
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    pub(super) fn start_saved_proxy(&mut self, saved_id: u64, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.proxy_dialog.as_ref() else {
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
            self.set_proxy_dialog_error("已保存的代理规则不存在".to_owned(), cx);
            return;
        };
        if let Some(dialog) = self.proxy_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some(format!("正在启动已保存规则 · {}", saved.mode.label()));
        }
        let task = cx.background_executor().spawn(async move {
            let result = match saved.mode {
                ProxyMode::Local => runtime
                    .start_local_proxy_blocking(&saved.node_id, saved.port)
                    .map(|info| format!("已启动本地代理 · {}", info.local_address)),
                ProxyMode::Remote => runtime
                    .start_remote_socks_blocking(&saved.node_id, &saved.bind_host, saved.port)
                    .map(|info| {
                        format!(
                            "已启动远程 SOCKS · 远端 {}:{}",
                            info.bind_host, info.bind_port
                        )
                    }),
            };
            let local = runtime.list_local_proxies_blocking();
            let remote = runtime.list_remote_socks_blocking();
            (result, local, remote)
        });
        cx.spawn(async move |this, cx| {
            let (result, local, remote) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_start_proxy(result, local, remote, cx);
            });
        })
        .detach();
    }

    pub(super) fn stop_proxy(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.proxy_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        if let Some(dialog) = self.proxy_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.status = Some("正在停止代理并释放监听…".to_owned());
        }
        let task = cx.background_executor().spawn(async move {
            let stopped = runtime.stop_local_proxy_blocking(id);
            let local = runtime.list_local_proxies_blocking();
            let remote = runtime.list_remote_socks_blocking();
            (stopped, local, remote)
        });
        cx.spawn(async move |this, cx| {
            let (stopped, local, remote) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_stop_proxy(stopped, local, remote, cx);
            });
        })
        .detach();
    }

    fn finish_stop_proxy(
        &mut self,
        result: Result<bool, RuntimeError>,
        local: Result<Vec<LocalProxyInfo>, RuntimeError>,
        remote: Result<Vec<RemoteSocksInfo>, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.proxy_dialog.as_mut() else {
            return;
        };
        dialog.busy = false;
        if let Ok(local) = local {
            dialog.local_proxies = local;
        }
        if let Ok(remote) = remote {
            dialog.remote_socks = remote;
        }
        match result {
            Ok(true) => {
                dialog.error = None;
                dialog.status = Some("已停止代理并释放监听与 SSH 连接".to_owned());
            }
            Ok(false) => {
                dialog.error = Some("代理实例已不存在".to_owned());
                dialog.status = None;
            }
            Err(error) => {
                let message = format!("停止代理失败 ({}): {error}", error.code());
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

    pub(super) fn delete_saved_proxy(&mut self, saved_id: u64, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(dialog) = self.proxy_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let mut updated = dialog.saved.clone();
        updated.retain(|item| item.id != saved_id);
        match save_saved_proxies(&runtime, &updated) {
            Ok(()) => {
                if let Some(dialog) = self.proxy_dialog.as_mut() {
                    dialog.saved = updated;
                    dialog.error = None;
                    dialog.status = Some("已删除保存的代理规则".to_owned());
                }
            }
            Err(error) => {
                self.set_proxy_dialog_error(format!("删除代理规则失败：{error}"), cx);
                return;
            }
        }
        cx.notify();
    }

    fn set_proxy_dialog_error(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(dialog) = self.proxy_dialog.as_mut() {
            dialog.error = Some(message.clone());
            dialog.status = None;
        }
        self.model.activity = message;
        cx.notify();
    }

    pub(super) fn proxy_dialog_overlay(
        &self,
        dialog: &ProxyDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_start = dialog.node_online && dialog.node_id.is_some() && !dialog.busy;
        let mut active_rows = Vec::new();
        for info in &dialog.local_proxies {
            let proxy_id = info.id;
            active_rows.push(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(7.))
                    .bg(theme::surface_raised())
                    .px(px(9.))
                    .py(px(7.))
                    .child(proxy_badge("本地", theme::success()))
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(10.5))
                            .text_color(theme::success())
                            .child(info.local_address.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child("SOCKS5 + HTTP CONNECT"),
                    )
                    .child(proxy_stats(info.stats, cx))
                    .child(proxy_node(&info.node_name, cx))
                    .child(proxy_stop_button(proxy_id, dialog.busy, cx)),
            );
        }
        for info in &dialog.remote_socks {
            let proxy_id = info.id;
            active_rows.push(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(7.))
                    .bg(theme::surface_raised())
                    .px(px(9.))
                    .py(px(7.))
                    .child(proxy_badge("远程 SOCKS", theme::violet()))
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(10.5))
                            .text_color(theme::success())
                            .child(format!("{}:{}", info.bind_host, info.bind_port)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child(format!("回环中继 {}", info.local_address)),
                    )
                    .child(proxy_stats(info.stats, cx))
                    .child(proxy_node(&info.node_name, cx))
                    .child(proxy_stop_button(proxy_id, dialog.busy, cx)),
            );
        }
        let active_list = if active_rows.is_empty() {
            div()
                .id("proxy-empty")
                .py(px(12.))
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child("当前没有活动的网络代理")
                .test_support()
                .into_any_element()
        } else {
            v_flex()
                .id("proxy-list")
                .w_full()
                .gap(px(6.))
                .children(active_rows)
                .test_support()
                .into_any_element()
        };
        let saved_list = if dialog.saved.is_empty() {
            div()
                .py(px(7.))
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child("尚无已保存代理规则")
                .into_any_element()
        } else {
            v_flex()
                .id("proxy-saved-list")
                .w_full()
                .gap(px(6.))
                .children(dialog.saved.iter().map(|saved| {
                    let saved_id = saved.id;
                    h_flex()
                        .id(format!("proxy-saved-{saved_id}"))
                        .w_full()
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(7.))
                        .bg(theme::surface_raised())
                        .px(px(9.))
                        .py(px(7.))
                        .child(proxy_badge(
                            saved.mode.label(),
                            if saved.mode == ProxyMode::Remote {
                                theme::violet()
                            } else {
                                theme::accent()
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(10.5))
                                .text_color(theme::text_body())
                                .child(if saved.mode == ProxyMode::Remote {
                                    format!(
                                        "远端 {}:{}",
                                        saved.bind_host,
                                        if saved.port == 0 {
                                            "自动".to_owned()
                                        } else {
                                            saved.port.to_string()
                                        }
                                    )
                                } else {
                                    format!(
                                        "127.0.0.1:{}",
                                        if saved.port == 0 {
                                            "自动".to_owned()
                                        } else {
                                            saved.port.to_string()
                                        }
                                    )
                                }),
                        )
                        .child(proxy_node(&saved.node_name, cx))
                        .child(
                            Button::new(format!("proxy-saved-start-{saved_id}"))
                                .secondary()
                                .h(px(24.))
                                .px(px(7.))
                                .rounded(px(5.))
                                .disabled(dialog.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.start_saved_proxy(saved_id, cx);
                                }))
                                .label("启动"),
                        )
                        .child(
                            Button::new(format!("proxy-saved-delete-{saved_id}"))
                                .ghost()
                                .h(px(24.))
                                .px(px(7.))
                                .rounded(px(5.))
                                .disabled(dialog.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_saved_proxy(saved_id, cx);
                                }))
                                .label("删除"),
                        )
                        .test_support()
                        .into_any_element()
                }))
                .into_any_element()
        };
        let port_label = if dialog.mode == ProxyMode::Local {
            "本地监听端口"
        } else {
            "远端监听端口"
        };
        div()
            .id("proxy-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .id("proxy-dialog")
                    .w(px(720.))
                    .max_h(px(780.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .test_support()
                    .child(
                        h_flex()
                    .px(px(18.))
                    .py(px(15.))
                    .gap(px(11.))
                    .items_center()
                    .border_b_1()
                    .border_color(theme::hairline_soft())
                    .child(icon_tile(IconName::Globe, theme::accent(), 36.))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child("SOCKS / HTTP 代理"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_muted())
                                    .child(format!(
                                        "当前节点 · {} · 所有代理仅监听回环地址",
                                        dialog.node_name
                                    )),
                            ),
                    )
                    .child(
                        Button::new("proxy-close")
                            .ghost()
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(7.))
                            .disabled(dialog.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_proxy_dialog(cx);
                            }))
                            .child(theme::icon(IconName::X, 14., theme::text_muted())),
                    ),
            )
            .child(
                v_flex()
                    .p(px(18.))
                    .gap(px(12.))
                    .child(section_label("活动代理"))
                    .child(active_list)
                    .child(section_label("已保存代理"))
                    .child(saved_list)
                    .child(section_label("新建代理"))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                Button::new("proxy-mode-local")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .disabled(dialog.busy || dialog.mode == ProxyMode::Local)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_proxy_mode(ProxyMode::Local, cx);
                                    }))
                                    .label("本地 SOCKS + HTTP"),
                            )
                            .child(
                                Button::new("proxy-mode-remote")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .disabled(dialog.busy || dialog.mode == ProxyMode::Remote)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_proxy_mode(ProxyMode::Remote, cx);
                                    }))
                                    .label("远程 SOCKS"),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                v_flex()
                                    .w(px(150.))
                                    .gap(px(4.))
                                    .child(field_label(port_label))
                                    .child(Input::new(&dialog.port).id("proxy-port")),
                            )
                            .when(dialog.mode == ProxyMode::Remote, |this| {
                                this.child(
                                    v_flex()
                                        .flex_1()
                                        .gap(px(4.))
                                        .child(field_label("远端监听地址"))
                                        .child(
                                            Input::new(&dialog.bind_host)
                                                .id("proxy-bind-host"),
                                        ),
                                )
                            })
                            .child(
                                Button::new("proxy-submit")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .disabled(!can_start)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_proxy(cx);
                                    }))
                                    .label("启动"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child(if dialog.mode == ProxyMode::Remote {
                                "远程 SOCKS：远端回环端口 → SSH 远程转发 → 本机动态中继；远端客户端可获得该节点可达网络。端口 0 由服务端分配。"
                            } else {
                                "本地代理：在 127.0.0.1 同时提供 SOCKS5 与 HTTP CONNECT，域名解析和连接经当前节点的 SSH 通道完成，不修改系统代理。"
                            }),
                    )
                    .when_some(dialog.status.clone(), |this, status| {
                        this.child(
                            div()
                                .id("proxy-status")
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
                                .id("proxy-error")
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
                        Button::new("proxy-cancel")
                            .ghost()
                            .h(px(32.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .disabled(dialog.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_proxy_dialog(cx);
                            }))
                            .label("关闭"),
                    ),
                ),
            )
            .test_support()
            .into_any_element()
    }
}

fn proxy_badge(label: &str, tone: Hsla) -> AnyElement {
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(tone.opacity(0.12))
        .text_size(px(9.))
        .text_color(tone)
        .child(label.to_owned())
        .into_any_element()
}

fn proxy_node(node_name: &str, cx: &Context<OrbitShell>) -> AnyElement {
    div()
        .max_w(px(120.))
        .flex_shrink_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(9.5))
        .text_color(theme::text_faint())
        .font_family(cx.theme().mono_font_family.clone())
        .child(node_name.to_owned())
        .into_any_element()
}

fn proxy_stats(stats: orbit_runtime::LocalProxyStats, cx: &Context<OrbitShell>) -> AnyElement {
    div()
        .flex_shrink_0()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(9.))
        .text_color(theme::text_faint())
        .child(format!(
            "{} 活跃 · {} 累计",
            stats.active_connections, stats.total_connections
        ))
        .into_any_element()
}

fn proxy_stop_button(id: u64, busy: bool, cx: &mut Context<OrbitShell>) -> AnyElement {
    Button::new(format!("proxy-stop-{id}"))
        .ghost()
        .h(px(24.))
        .px(px(7.))
        .rounded(px(5.))
        .disabled(busy)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.stop_proxy(id, cx);
        }))
        .label("停止")
        .into_any_element()
}

fn section_label(label: &str) -> AnyElement {
    div()
        .text_size(px(10.5))
        .font_medium()
        .text_color(theme::text_muted())
        .child(label.to_owned())
        .into_any_element()
}

fn field_label(label: &str) -> AnyElement {
    div()
        .text_size(px(9.5))
        .text_color(theme::text_faint())
        .child(label.to_owned())
        .into_any_element()
}

fn normalize_proxy_loopback(value: &str) -> String {
    let trimmed = value.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    match trimmed.as_str() {
        "::1" => "::1".to_owned(),
        _ => "127.0.0.1".to_owned(),
    }
}

fn load_saved_proxies(runtime: &NativeRuntime) -> Vec<SavedProxy> {
    runtime
        .settings_blocking()
        .ok()
        .and_then(|settings| settings.extra.get(SAVED_PROXIES_SETTING_KEY).cloned())
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_u64()?;
                    let node_id = item.get("nodeId")?.as_str()?.trim().to_owned();
                    if node_id.is_empty() {
                        return None;
                    }
                    let mode = if item.get("mode").and_then(Value::as_str) == Some("remote-socks") {
                        ProxyMode::Remote
                    } else {
                        ProxyMode::Local
                    };
                    let port = item
                        .get("port")
                        .and_then(Value::as_u64)
                        .and_then(|port| u16::try_from(port).ok())?;
                    let bind_host = item
                        .get("bindHost")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(normalize_proxy_loopback)
                        .unwrap_or_else(|| "127.0.0.1".to_owned());
                    let node_name = item
                        .get("nodeName")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&node_id)
                        .to_owned();
                    Some(SavedProxy {
                        id,
                        node_id,
                        node_name,
                        mode,
                        port,
                        bind_host,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn save_saved_proxies(runtime: &NativeRuntime, saved: &[SavedProxy]) -> Result<(), String> {
    let value = json!(
        saved
            .iter()
            .map(|item| json!({
                "id": item.id,
                "nodeId": item.node_id,
                "nodeName": item.node_name,
                "mode": item.mode.as_str(),
                "port": item.port,
                "bindHost": item.bind_host,
            }))
            .collect::<Vec<_>>()
    );
    runtime
        .update_settings_blocking(move |settings| {
            settings
                .extra
                .insert(SAVED_PROXIES_SETTING_KEY.to_owned(), value);
        })
        .map(|_| ())
        .map_err(|error| error.to_string())
}

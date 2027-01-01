//! 本地端口转发管理对话框。

use orbit_runtime::PortForwardInfo;

use super::*;

pub(super) struct PortForwardDialog {
    pub(super) node_id: Option<String>,
    pub(super) node_name: String,
    pub(super) node_online: bool,
    pub(super) local_port: Entity<InputState>,
    pub(super) remote_host: Entity<InputState>,
    pub(super) remote_port: Entity<InputState>,
    pub(super) forwards: Vec<PortForwardInfo>,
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
        self.backup_dialog = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.forward_dialog = Some(PortForwardDialog {
            node_id,
            node_name,
            node_online,
            local_port,
            remote_host,
            remote_port,
            forwards,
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

    pub(super) fn submit_local_forward(&mut self, cx: &mut Context<Self>) {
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
        if let Some(dialog) = self.forward_dialog.as_mut() {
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
            (stopped, forwards)
        });
        cx.spawn(async move |this, cx| {
            let (result, forwards) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_stop_local_forward(result, forwards, cx);
            });
        })
        .detach();
    }

    fn finish_stop_local_forward(
        &mut self,
        result: Result<bool, RuntimeError>,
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
            Ok(true) => {
                dialog.error = None;
                dialog.status = Some("已停止端口转发并释放本地监听".to_owned());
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
        let forward_rows = if dialog.forwards.is_empty() {
            div()
                .py(px(14.))
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child("当前没有活动的本地端口转发")
                .into_any_element()
        } else {
            v_flex()
                .id("forward-list")
                .w_full()
                .gap(px(6.))
                .children(dialog.forwards.iter().map(|info| {
                    let forward_id = info.id;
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
                                            .child("本地端口转发"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(format!(
                                                "当前节点 · {} · 仅监听 127.0.0.1",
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
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_medium()
                                            .text_color(theme::text_muted())
                                            .child("新建转发"),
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
                                            .child("格式：本地端口（0 表示自动分配） · 远端主机 · 远端端口；停止或锁定工作区会释放监听与 SSH 连接。"),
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

//! 节点编辑器与删除确认弹层。

use super::*;

impl OrbitShell {
    pub(super) fn open_create_node(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("例如 edge-gateway-01"));
        let host =
            cx.new(|cx| InputState::new(window, cx).placeholder("IP 或域名，例如 10.0.12.8"));
        let port = cx.new(|cx| InputState::new(window, cx).placeholder("22"));
        let user = cx.new(|cx| InputState::new(window, cx).placeholder("root"));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("登录密码")
        });
        let key_material = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("粘贴 PEM 私钥内容（可选）")
                .rows(3)
        });
        let key_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder("本机私钥路径，例如 ~/.ssh/id_ed25519")
        });
        let proxy_jump = cx
            .new(|cx| InputState::new(window, cx).placeholder("可选：user@bastion:22，最多 5 级"));
        let group = cx.new(|cx| InputState::new(window, cx).placeholder("可选：如 prod / staging"));
        let remark = cx.new(|cx| InputState::new(window, cx).placeholder("可选备注"));
        port.update(cx, |state, cx| state.set_value("22", window, cx));
        user.update(cx, |state, cx| state.set_value("root", window, cx));
        name.update(cx, |state, cx| state.focus(window, cx));

        self.delete_confirm = None;
        self.node_editor = Some(NodeEditor {
            mode: NodeEditorMode::Create,
            name,
            host,
            port,
            user,
            password,
            key_material,
            key_path,
            proxy_jump,
            group,
            remark,
            auth_method: AuthMethodChoice::Password,
            original_auth: AuthMethodChoice::Password,
            has_credential: false,
            error: None,
            reset_host_key_confirm: false,
        });
        cx.notify();
    }

    pub(super) fn open_edit_node(
        &mut self,
        node: &NodeSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("例如 edge-gateway-01"));
        let host =
            cx.new(|cx| InputState::new(window, cx).placeholder("IP 或域名，例如 10.0.12.8"));
        let port = cx.new(|cx| InputState::new(window, cx).placeholder("22"));
        let user = cx.new(|cx| InputState::new(window, cx).placeholder("root"));
        let password_placeholder = if node.has_credential {
            "留空则保留现有登录密码"
        } else {
            "输入登录密码"
        };
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(password_placeholder)
        });
        let key_material = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("粘贴新的 PEM 私钥内容（留空则保留现有私钥）")
                .rows(3)
        });
        let key_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if node.has_credential {
                "留空则保留现有私钥路径"
            } else {
                "本机私钥路径，例如 ~/.ssh/id_ed25519"
            })
        });
        let proxy_jump = cx
            .new(|cx| InputState::new(window, cx).placeholder("可选：user@bastion:22，最多 5 级"));
        let group = cx.new(|cx| InputState::new(window, cx).placeholder("可选：如 prod / staging"));
        let remark = cx.new(|cx| InputState::new(window, cx).placeholder("可选备注"));
        name.update(cx, |state, cx| {
            state.set_value(node.name.clone(), window, cx);
        });
        host.update(cx, |state, cx| {
            state.set_value(node.host.clone(), window, cx);
        });
        port.update(cx, |state, cx| {
            state.set_value(node.port.to_string(), window, cx);
        });
        user.update(cx, |state, cx| {
            state.set_value(node.user.clone(), window, cx);
        });
        proxy_jump.update(cx, |state, cx| {
            state.set_value(node.proxy_jump.clone(), window, cx);
        });
        group.update(cx, |state, cx| {
            state.set_value(node.group.clone(), window, cx);
        });
        remark.update(cx, |state, cx| {
            state.set_value(node.remark.clone(), window, cx);
        });
        name.update(cx, |state, cx| state.focus(window, cx));

        let auth_method = AuthMethodChoice::from_auth_method(node.auth_method);
        self.delete_confirm = None;
        self.node_editor = Some(NodeEditor {
            mode: NodeEditorMode::Edit {
                id: node.id.clone(),
            },
            name,
            host,
            port,
            user,
            password,
            key_material,
            key_path,
            proxy_jump,
            group,
            remark,
            auth_method,
            original_auth: auth_method,
            has_credential: node.has_credential,
            error: None,
            reset_host_key_confirm: false,
        });
        cx.notify();
    }

    pub(super) fn close_node_editor(&mut self, cx: &mut Context<Self>) {
        self.node_editor = None;
        cx.notify();
    }

    pub(super) fn begin_reset_host_key(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.node_editor.as_mut() {
            editor.reset_host_key_confirm = true;
            editor.error = None;
        }
        cx.notify();
    }

    pub(super) fn cancel_reset_host_key(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.node_editor.as_mut() {
            editor.reset_host_key_confirm = false;
        }
        cx.notify();
    }

    pub(super) fn confirm_reset_host_key(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.node_editor.as_ref() else {
            return;
        };
        let NodeEditorMode::Edit { id } = &editor.mode else {
            return;
        };
        let id = id.clone();
        let Some(runtime) = self.open_runtime() else {
            if let Some(editor) = self.node_editor.as_mut() {
                editor.error = Some("当前为预览工作区，无法重置主机密钥。".to_owned());
            }
            cx.notify();
            return;
        };
        match runtime.reset_host_key_blocking(&id) {
            Ok(machine) => {
                self.pending_host_key = None;
                self.host_key_error = None;
                self.model = model_from_runtime(&runtime);
                if let Some(index) = self.model.nodes.iter().position(|node| node.id == id) {
                    self.model.select_node(index);
                }
                self.model.activity = format!(
                    "已重置 {} 的主机密钥，请重新探测并确认指纹",
                    if machine.name.trim().is_empty() {
                        machine.host
                    } else {
                        machine.name
                    }
                );
                if let Some(editor) = self.node_editor.as_mut() {
                    editor.reset_host_key_confirm = false;
                    editor.error = None;
                }
            }
            Err(error) => {
                if let Some(editor) = self.node_editor.as_mut() {
                    editor.reset_host_key_confirm = false;
                    editor.error = Some(format!("重置主机密钥失败 ({}): {error}", error.code()));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn submit_node_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.node_editor.as_ref() else {
            return;
        };
        let input = match node_input_from_editor(editor, cx) {
            Ok(input) => input,
            Err(message) => {
                if let Some(editor) = self.node_editor.as_mut() {
                    editor.error = Some(message);
                }
                cx.notify();
                return;
            }
        };
        let mode = editor.mode.clone();
        let Some(runtime) = self.open_runtime() else {
            if let Some(editor) = self.node_editor.as_mut() {
                editor.error = Some(
                    "当前为预览工作区，节点不会写入 SQLite。使用 --data-dir 打开真实工作区后再保存。"
                        .into(),
                );
            }
            cx.notify();
            return;
        };

        match mode {
            NodeEditorMode::Create => match runtime.create_node_blocking(input) {
                Ok(machine) => {
                    let id = machine.id.to_string();
                    let label = if machine.name.trim().is_empty() {
                        machine.host.clone()
                    } else {
                        machine.name.clone()
                    };
                    self.node_editor = None;
                    self.node_group_filter = None;
                    self.host_key_error = None;
                    self.pending_host_key = None;
                    self.model = model_from_runtime(&runtime);
                    if let Some(index) = self.model.nodes.iter().position(|node| node.id == id) {
                        self.model.select_node(index);
                    }
                    self.model.activity = format!(
                        "已创建节点 {label} · {}@{}:{}",
                        machine.user, machine.host, machine.port
                    );
                }
                Err(error) => {
                    if let Some(editor) = self.node_editor.as_mut() {
                        editor.error = Some(format!("创建失败 ({}): {error}", error.code()));
                    }
                }
            },
            NodeEditorMode::Edit { id } => match runtime.update_node_blocking(&id, input) {
                Ok(update) => {
                    let machine = update.machine;
                    let label = if machine.name.trim().is_empty() {
                        machine.host.clone()
                    } else {
                        machine.name.clone()
                    };
                    self.node_editor = None;
                    self.host_key_error = None;
                    self.pending_host_key = None;
                    self.model = model_from_runtime(&runtime);
                    if let Some(index) = self.model.nodes.iter().position(|node| node.id == id) {
                        self.model.select_node(index);
                    }
                    self.model.activity = if update.connection_change.target_changed {
                        format!("已保存节点 {label} · 连接目标已变更，请重新确认主机密钥")
                    } else {
                        format!("已保存节点 {label}")
                    };
                }
                Err(error) => {
                    if let Some(editor) = self.node_editor.as_mut() {
                        editor.error = Some(format!("保存失败 ({}): {error}", error.code()));
                    }
                }
            },
        }
        cx.notify();
    }

    pub(super) fn request_delete_node(&mut self, node: NodeSummary, cx: &mut Context<Self>) {
        self.node_editor = None;
        self.delete_confirm = Some(DeleteConfirm { node, error: None });
        cx.notify();
    }

    pub(super) fn cancel_delete_node(&mut self, cx: &mut Context<Self>) {
        self.delete_confirm = None;
        cx.notify();
    }

    pub(super) fn confirm_delete_node(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.delete_confirm.as_ref() else {
            return;
        };
        let node = confirm.node.clone();
        let Some(runtime) = self.open_runtime() else {
            if let Some(confirm) = self.delete_confirm.as_mut() {
                confirm.error = Some("当前为预览工作区，节点不会从 SQLite 中删除。".to_owned());
            }
            cx.notify();
            return;
        };
        match runtime.delete_node_blocking(&node.id) {
            Ok(deleted) => {
                self.delete_confirm = None;
                self.pending_host_key = None;
                self.host_key_error = None;
                self.model = model_from_runtime(&runtime);
                self.model.activity = if deleted {
                    format!("已删除节点 {}", node.name)
                } else {
                    format!("节点 {} 已不存在", node.name)
                };
            }
            Err(error) => {
                if let Some(confirm) = self.delete_confirm.as_mut() {
                    confirm.error = Some(format!("删除失败 ({}): {error}", error.code()));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn node_editor_overlay(
        &self,
        editor: &NodeEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_edit = matches!(editor.mode, NodeEditorMode::Edit { .. });
        let runtime_open = self.is_runtime_open();
        let title = if is_edit {
            "编辑节点"
        } else {
            "新建节点"
        };
        let subtitle = if is_edit {
            "更新连接信息与凭据，保存后立即写入本地 SQLite 工作区。"
        } else {
            "将一台服务器接入本地工作区，登录凭据只保存在本机加密金库。"
        };

        let mut form = v_flex().id("node-editor-form").p(px(18.)).gap(px(12.));
        if !runtime_open {
            form = form.child(notice_banner(
                theme::warning(),
                IconName::Info,
                "当前为预览工作区：可以填写并校验表单，但不会写入 SQLite。使用 --data-dir 打开真实工作区后可保存。",
            ));
        }
        if let Some(error) = editor.error.clone() {
            form = form.child(
                div()
                    .id("node-form-error")
                    .w_full()
                    .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
                    .test_support(),
            );
        }

        form = form
            .child(
                h_flex()
                    .items_start()
                    .gap(px(10.))
                    .child(div().flex_1().min_w_0().child(form_field(
                        "名称",
                        Input::new(&editor.name).id("node-form-name").w_full(),
                    )))
                    .child(div().flex_1().min_w_0().child(form_field(
                        "分组",
                        Input::new(&editor.group).id("node-form-group").w_full(),
                    ))),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap(px(10.))
                    .child(div().flex_1().min_w_0().child(form_field(
                        "主机地址 *",
                        Input::new(&editor.host).id("node-form-host").w_full(),
                    )))
                    .child(div().w(px(92.)).flex_shrink_0().child(form_field(
                        "端口 *",
                        Input::new(&editor.port).id("node-form-port").w_full(),
                    )))
                    .child(div().w(px(140.)).flex_shrink_0().child(form_field(
                        "用户名 *",
                        Input::new(&editor.user).id("node-form-user").w_full(),
                    ))),
            )
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child("认证方式"),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(4.))
                            .p(px(3.))
                            .rounded(px(9.))
                            .bg(theme::surface_inset())
                            .border_1()
                            .border_color(theme::hairline_soft())
                            .child(self.auth_chip(
                                AuthMethodChoice::Password,
                                editor.auth_method,
                                cx,
                            ))
                            .child(self.auth_chip(AuthMethodChoice::Key, editor.auth_method, cx))
                            .when(is_edit && editor.has_credential, |this| {
                                this.child(
                                    div()
                                        .flex_1()
                                        .px(px(8.))
                                        .text_size(px(10.))
                                        .text_color(theme::text_faint())
                                        .child("已保存凭据 · 留空保持不变"),
                                )
                            }),
                    ),
            );

        form = match editor.auth_method {
            AuthMethodChoice::Password => form.child(form_field(
                "登录密码",
                Input::new(&editor.password)
                    .id("node-form-password")
                    .w_full(),
            )),
            AuthMethodChoice::Key => form.child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child("私钥"),
                    )
                    .child(Textarea::new(&editor.key_material).w_full())
                    .child(
                        Input::new(&editor.key_path)
                            .id("node-form-key-path")
                            .w_full(),
                    ),
            ),
        };

        form = form.child(
            h_flex()
                .items_start()
                .gap(px(10.))
                .child(
                    div().flex_1().min_w_0().child(form_field(
                        "跳板机 ProxyJump",
                        Input::new(&editor.proxy_jump)
                            .id("node-form-proxy")
                            .w_full(),
                    )),
                )
                .child(div().flex_1().min_w_0().child(form_field(
                    "备注",
                    Input::new(&editor.remark).id("node-form-remark").w_full(),
                ))),
        );

        let submit_label = if is_edit {
            "保存修改"
        } else {
            "创建节点"
        };
        let footer_hint = if is_edit {
            "目标地址或端口变更后，需要重新确认主机密钥"
        } else {
            "凭据仅保存在本地加密工作区，不会上传"
        };

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x040A12D9))
            .child(
                v_flex()
                    .w(px(640.))
                    .max_h(px(748.))
                    .overflow_hidden()
                    .rounded(px(18.))
                    .border_1()
                    .border_color(theme::hairline_strong())
                    .bg(theme::gradient(
                        160.,
                        theme::surface_raised(),
                        theme::surface(),
                    ))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(11.))
                            .px(px(18.))
                            .py(px(16.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .size(px(34.))
                                    .flex_shrink_0()
                                    .rounded(px(10.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(theme::accent().opacity(0.12))
                                    .border_1()
                                    .border_color(theme::accent().opacity(0.22))
                                    .child(theme::icon(
                                        if is_edit {
                                            IconName::Pencil
                                        } else {
                                            IconName::UserPlus
                                        },
                                        16.,
                                        theme::accent(),
                                    )),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(subtitle),
                                    ),
                            )
                            .child(
                                div()
                                    .id("node-modal-close")
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_hover()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_node_editor(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 15., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(form)
                    .when(editor.reset_host_key_confirm, |this| {
                        this.child(
                            h_flex()
                                .flex_shrink_0()
                                .gap(px(8.))
                                .items_center()
                                .px(px(18.))
                                .py(px(9.))
                                .bg(theme::warning().opacity(0.08))
                                .border_t_1()
                                .border_color(theme::warning().opacity(0.22))
                                .child(theme::icon(
                                    IconName::CircleAlert,
                                    12.,
                                    theme::warning(),
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(10.))
                                        .text_color(theme::warning())
                                        .child("将清除本机保存的主机指纹与 known_hosts 条目，下一次连接必须重新确认。"),
                                )
                                .child(
                                    Button::new("node-reset-host-key-confirm")
                                        .outline()
                                        .h(px(26.))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_reset_host_key(cx);
                                        }))
                                        .label("确认重置"),
                                )
                                .child(
                                    Button::new("node-reset-host-key-cancel")
                                        .ghost()
                                        .h(px(26.))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_reset_host_key(cx);
                                        }))
                                        .label("取消"),
                                )
                        )
                    })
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
                                    .text_size(px(10.))
                                    .text_color(theme::text_faint())
                                    .child(footer_hint),
                            )
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .when(is_edit && runtime_open, |this| {
                                        this.child(
                                            Button::new("node-reset-host-key")
                                                .ghost()
                                                .h(px(32.))
                                                .px(px(10.))
                                                .rounded(px(8.))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.begin_reset_host_key(cx);
                                                }))
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(theme::warning())
                                                        .child("重置主机密钥"),
                                                ),
                                        )
                                    })
                                    .child(
                                        Button::new("node-modal-cancel")
                                            .ghost()
                                            .h(px(32.))
                                            .px(px(12.))
                                            .rounded(px(8.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.close_node_editor(cx);
                                            }))
                                            .label("取消"),
                                    )
                                    .child(
                                        Button::new("node-form-submit")
                                            .primary()
                                            .h(px(32.))
                                            .px(px(14.))
                                            .rounded(px(8.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.submit_node_editor(cx);
                                            }))
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(theme::icon(
                                                        if is_edit {
                                                            IconName::Save
                                                        } else {
                                                            IconName::Plus
                                                        },
                                                        13.,
                                                        theme::accent_ink(),
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(12.))
                                                            .font_semibold()
                                                            .text_color(theme::accent_ink())
                                                            .child(submit_label),
                                                    ),
                                            ),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn auth_chip(
        &self,
        method: AuthMethodChoice,
        selected: AuthMethodChoice,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = method == selected;
        let icon = match method {
            AuthMethodChoice::Password => IconName::KeyRound,
            AuthMethodChoice::Key => IconName::ShieldCheck,
        };
        div()
            .id(match method {
                AuthMethodChoice::Password => "auth-password",
                AuthMethodChoice::Key => "auth-key",
            })
            .flex_1()
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .rounded(px(7.))
            .border_1()
            .border_color(if active {
                theme::hairline_strong()
            } else {
                theme::transparent()
            })
            .bg(if active {
                theme::surface_raised()
            } else {
                theme::transparent()
            })
            .cursor_pointer()
            .hover(|style| style.bg(theme::surface_hover()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(editor) = this.node_editor.as_mut() {
                    editor.auth_method = method;
                    editor.error = None;
                }
                cx.notify();
            }))
            .child(theme::icon(
                icon,
                13.,
                if active {
                    theme::accent()
                } else {
                    theme::text_muted()
                },
            ))
            .child(
                div()
                    .text_size(px(11.))
                    .font_medium()
                    .text_color(if active {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(method.label()),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn delete_confirm_overlay(
        &self,
        confirm: &DeleteConfirm,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x040A12D9))
            .child(
                v_flex()
                    .w(px(440.))
                    .overflow_hidden()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(theme::hairline_strong())
                    .bg(theme::gradient(160., theme::surface_raised(), theme::surface()))
                    .child(
                        v_flex()
                            .p(px(20.))
                            .gap(px(12.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(icon_tile(IconName::Trash, theme::danger(), 38.))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(16.))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child("删除节点"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .text_color(theme::text_muted())
                                                    .child(confirm.node.name.clone()),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme::text_muted())
                                    .child("删除后，该节点的登录凭据、主机指纹与本地记录都会从工作区移除，此操作不可撤销。"),
                            )
                            .when_some(confirm.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .id("delete-error")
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
                            .justify_end()
                            .gap(px(8.))
                            .px(px(20.))
                            .py(px(14.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                Button::new("delete-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_delete_node(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("delete-confirm")
                                    .danger()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete_node(cx);
                                    }))
                                    .label("删除节点"),
                            ),
                    ),
            )
            .into_any_element()
    }
}

pub(super) fn form_field(label: &'static str, child: impl IntoElement) -> AnyElement {
    v_flex()
        .gap(px(5.))
        .w_full()
        .child(
            div()
                .text_size(px(10.5))
                .font_medium()
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(child)
        .into_any_element()
}

pub(super) fn node_input_from_editor(
    editor: &NodeEditor,
    cx: &App,
) -> Result<MachineInput, String> {
    let name = editor.name.read(cx).value().trim().to_owned();
    let host = editor.host.read(cx).value().trim().to_owned();
    if host.is_empty() {
        return Err("请输入主机地址".to_owned());
    }
    let port_text = editor.port.read(cx).value().trim().to_owned();
    let port: u32 = port_text
        .parse()
        .map_err(|_| "端口必须是 1-65535 的整数".to_owned())?;
    if port == 0 || port > 65_535 {
        return Err("端口必须是 1-65535 的整数".to_owned());
    }
    let user = editor.user.read(cx).value().trim().to_owned();
    if user.is_empty() {
        return Err("请输入登录用户名".to_owned());
    }
    let proxy_jump = editor.proxy_jump.read(cx).value().trim().to_owned();
    let group = editor.group.read(cx).value().trim().to_owned();
    let remark = editor.remark.read(cx).value().trim().to_owned();
    let editing = matches!(editor.mode, NodeEditorMode::Edit { .. });

    let mut auth_value: Option<SecretString> = None;
    let mut key_path: Option<String> = None;
    match editor.auth_method {
        AuthMethodChoice::Password => {
            let password = editor.password.read(cx).value().to_string();
            if password.is_empty() {
                let can_keep = editing
                    && editor.original_auth == AuthMethodChoice::Password
                    && editor.has_credential;
                if !can_keep {
                    return Err("请输入登录密码".to_owned());
                }
            } else {
                auth_value = Some(SecretString::from(password));
            }
        }
        AuthMethodChoice::Key => {
            let material = editor.key_material.read(cx).value().to_string();
            let path = editor.key_path.read(cx).value().trim().to_owned();
            if material.trim().is_empty() && path.is_empty() {
                let can_keep = editing
                    && editor.original_auth == AuthMethodChoice::Key
                    && editor.has_credential;
                if !can_keep {
                    return Err("请输入私钥内容或私钥文件路径".to_owned());
                }
            }
            if !material.trim().is_empty() {
                auth_value = Some(SecretString::from(material));
            }
            if !path.is_empty() {
                key_path = Some(path);
            }
        }
    }

    Ok(MachineInput {
        name: Some(name),
        host: Some(host),
        port: Some(port),
        user: Some(user),
        auth_method: Some(editor.auth_method.as_auth_method().as_str().to_owned()),
        auth_value,
        key_path,
        proxy_jump: Some(proxy_jump),
        group_id: Some(group),
        remark: Some(remark),
        ..MachineInput::default()
    })
}

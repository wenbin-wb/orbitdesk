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
        let totp_secret = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("可选：Base32 TOTP 密钥，如 JBSWY3DPEHPK3PXP")
        });
        let key_material = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("粘贴 OpenSSH / PEM 私钥或 PuTTY .ppk 内容（可选）")
                .rows(3)
        });
        let key_certificate = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("粘贴 OpenSSH 用户证书内容（可选，需与私钥匹配）")
                .rows(2)
        });
        let key_path = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("本机私钥路径（支持 OpenSSH / PEM / .ppk），如 ~/.ssh/id_ed25519")
        });
        let proxy_jump = cx
            .new(|cx| InputState::new(window, cx).placeholder("可选：user@bastion:22，最多 5 级"));
        let outbound_proxy_host =
            cx.new(|cx| InputState::new(window, cx).placeholder("代理主机，例如 127.0.0.1"));
        let outbound_proxy_port =
            cx.new(|cx| InputState::new(window, cx).placeholder("留空使用 1080 / 8080"));
        let outbound_proxy_username =
            cx.new(|cx| InputState::new(window, cx).placeholder("可选：SOCKS5 / HTTP 代理用户名"));
        let outbound_proxy_password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("可选：代理密码")
        });
        let outbound_proxy_command = cx.new(|cx| {
            InputState::new(window, cx).placeholder("ProxyCommand，例如 ssh -W %h:%p bastion")
        });
        let identity_agent = cx.new(|cx| {
            InputState::new(window, cx).placeholder("可选：Agent 套接字路径或 SSH_AUTH_SOCK")
        });
        let group = cx.new(|cx| InputState::new(window, cx).placeholder("可选：如 prod / staging"));
        let remark = cx.new(|cx| InputState::new(window, cx).placeholder("可选备注"));
        let tags = cx.new(|cx| InputState::new(window, cx).placeholder("逗号分隔，如 web, prod"));
        let keepalive_interval = cx.new(|cx| InputState::new(window, cx).placeholder("秒；0 关闭"));
        let keepalive_count = cx.new(|cx| InputState::new(window, cx).placeholder("1-100"));
        port.update(cx, |state, cx| state.set_value("22", window, cx));
        user.update(cx, |state, cx| state.set_value("root", window, cx));
        keepalive_interval.update(cx, |state, cx| state.set_value("60", window, cx));
        keepalive_count.update(cx, |state, cx| state.set_value("3", window, cx));
        name.update(cx, |state, cx| state.focus(window, cx));

        self.delete_confirm = None;
        self.node_editor = Some(NodeEditor {
            mode: NodeEditorMode::Create,
            protocol: MachineProtocol::Ssh,
            original_protocol: MachineProtocol::Ssh,
            name,
            host,
            port,
            user,
            password,
            totp_secret,
            key_material,
            key_certificate,
            key_path,
            proxy_jump,
            outbound_proxy_mode: orbit_domain::SshOutboundProxyMode::Direct,
            outbound_proxy_host,
            outbound_proxy_port,
            outbound_proxy_username,
            outbound_proxy_password,
            outbound_proxy_command,
            identity_agent,
            forward_agent: false,
            group,
            remark,
            tags,
            keepalive_interval,
            keepalive_count,
            identities_only: false,
            is_top: false,
            auth_method: AuthMethodChoice::Password,
            original_auth: AuthMethodChoice::Password,
            has_credential: false,
            has_totp_secret: false,
            clear_totp_secret: false,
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
        let auth_method = AuthMethodChoice::from_auth_method(node.auth_method);
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("例如 edge-gateway-01"));
        let host =
            cx.new(|cx| InputState::new(window, cx).placeholder("IP 或域名，例如 10.0.12.8"));
        let port = cx.new(|cx| InputState::new(window, cx).placeholder("22"));
        let user = cx.new(|cx| InputState::new(window, cx).placeholder("root"));
        let password_placeholder = if node.protocol == MachineProtocol::Telnet {
            if node.has_credential {
                "留空则保留现有 Telnet 密码（不会自动发送）"
            } else {
                "可选：本地保存的 Telnet 密码，不会自动发送"
            }
        } else {
            match (node.auth_method, node.has_credential) {
                (AuthMethod::Password, true) => "留空则保留现有登录密码",
                (AuthMethod::KeyboardInteractive, true) => "留空则保留现有回退密码",
                (AuthMethod::KeyboardInteractive, false) => {
                    "可选：首选/回退密码；动态码由 TOTP 密钥生成"
                }
                (AuthMethod::Password, false) => "输入登录密码",
                _ => "切换后可选：首选/回退密码",
            }
        };
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(password_placeholder)
        });
        let totp_secret = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(if node.has_totp_secret {
                    "留空则保留现有 TOTP 密钥"
                } else {
                    "可选：Base32 TOTP 密钥，如 JBSWY3DPEHPK3PXP"
                })
        });
        let key_material = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(if node.auth_method == AuthMethod::Key {
                    "粘贴新的私钥或 PuTTY .ppk 内容（留空则保留现有私钥）"
                } else {
                    "粘贴 OpenSSH / PEM 私钥或 PuTTY .ppk 内容（可选）"
                })
                .rows(3)
        });
        let key_certificate = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(if node.has_key_certificate {
                    "粘贴新的 OpenSSH 用户证书（留空则保留现有证书）"
                } else {
                    "粘贴 OpenSSH 用户证书内容（可选，需与私钥匹配）"
                })
                .rows(2)
        });
        key_certificate.update(cx, |state, cx| {
            state.set_value(node.key_certificate.clone(), window, cx);
        });
        let key_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder(
                if node.auth_method == AuthMethod::Key && node.has_credential {
                    "留空则保留现有私钥路径（支持 OpenSSH / PEM / .ppk）"
                } else {
                    "本机私钥路径（支持 OpenSSH / PEM / .ppk），如 ~/.ssh/id_ed25519"
                },
            )
        });
        let proxy_jump = cx
            .new(|cx| InputState::new(window, cx).placeholder("可选：user@bastion:22，最多 5 级"));
        let outbound_proxy_host =
            cx.new(|cx| InputState::new(window, cx).placeholder("代理主机，例如 127.0.0.1"));
        let outbound_proxy_port =
            cx.new(|cx| InputState::new(window, cx).placeholder("留空使用 1080 / 8080"));
        let outbound_proxy_username =
            cx.new(|cx| InputState::new(window, cx).placeholder("可选：SOCKS5 / HTTP 代理用户名"));
        let outbound_proxy_password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(if node.has_proxy_password {
                    "留空则保留现有代理密码"
                } else {
                    "可选：代理密码"
                })
        });
        let outbound_proxy_command = cx.new(|cx| {
            InputState::new(window, cx).placeholder("ProxyCommand，例如 ssh -W %h:%p bastion")
        });
        let identity_agent = cx.new(|cx| {
            InputState::new(window, cx).placeholder("可选：Agent 套接字路径或 SSH_AUTH_SOCK")
        });
        let group = cx.new(|cx| InputState::new(window, cx).placeholder("可选：如 prod / staging"));
        let remark = cx.new(|cx| InputState::new(window, cx).placeholder("可选备注"));
        let tags = cx.new(|cx| InputState::new(window, cx).placeholder("逗号分隔，如 web, prod"));
        let keepalive_interval = cx.new(|cx| InputState::new(window, cx).placeholder("秒；0 关闭"));
        let keepalive_count = cx.new(|cx| InputState::new(window, cx).placeholder("1-100"));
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
        outbound_proxy_host.update(cx, |state, cx| {
            state.set_value(node.outbound_proxy_host.clone(), window, cx);
        });
        outbound_proxy_port.update(cx, |state, cx| {
            state.set_value(
                if node.outbound_proxy_port == 0 {
                    String::new()
                } else {
                    node.outbound_proxy_port.to_string()
                },
                window,
                cx,
            );
        });
        outbound_proxy_username.update(cx, |state, cx| {
            state.set_value(node.outbound_proxy_username.clone(), window, cx);
        });
        outbound_proxy_command.update(cx, |state, cx| {
            state.set_value(node.outbound_proxy_command.clone(), window, cx);
        });
        identity_agent.update(cx, |state, cx| {
            state.set_value(node.identity_agent.clone(), window, cx);
        });
        group.update(cx, |state, cx| {
            state.set_value(node.group.clone(), window, cx);
        });
        remark.update(cx, |state, cx| {
            state.set_value(node.remark.clone(), window, cx);
        });
        tags.update(cx, |state, cx| {
            state.set_value(node.tags.join(", "), window, cx);
        });
        keepalive_interval.update(cx, |state, cx| {
            state.set_value(node.server_alive_interval.to_string(), window, cx);
        });
        keepalive_count.update(cx, |state, cx| {
            state.set_value(node.server_alive_count_max.to_string(), window, cx);
        });
        name.update(cx, |state, cx| state.focus(window, cx));

        self.delete_confirm = None;
        self.node_editor = Some(NodeEditor {
            mode: NodeEditorMode::Edit {
                id: node.id.clone(),
            },
            protocol: node.protocol,
            original_protocol: node.protocol,
            name,
            host,
            port,
            user,
            password,
            totp_secret,
            key_material,
            key_certificate,
            key_path,
            proxy_jump,
            outbound_proxy_mode: node.outbound_proxy_mode,
            outbound_proxy_host,
            outbound_proxy_port,
            outbound_proxy_username,
            outbound_proxy_password,
            outbound_proxy_command,
            identity_agent,
            forward_agent: node.forward_agent,
            group,
            remark,
            tags,
            keepalive_interval,
            keepalive_count,
            identities_only: node.identities_only,
            is_top: node.is_top,
            auth_method,
            original_auth: auth_method,
            has_credential: node.has_credential,
            has_totp_secret: node.has_totp_secret,
            clear_totp_secret: false,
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

        let mut form = v_flex()
            .id("node-editor-form")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p(px(18.))
            .gap(px(12.));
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
        let auth_controls: AnyElement = if editor.protocol == MachineProtocol::Ssh {
            v_flex()
                .gap(px(4.))
                .p(px(3.))
                .rounded(px(9.))
                .bg(theme::surface_inset())
                .border_1()
                .border_color(theme::hairline_soft())
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(4.))
                        .child(self.auth_chip(AuthMethodChoice::Password, editor.auth_method, cx))
                        .child(self.auth_chip(AuthMethodChoice::Key, editor.auth_method, cx)),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(4.))
                        .child(self.auth_chip(AuthMethodChoice::Agent, editor.auth_method, cx))
                        .child(self.auth_chip(
                            AuthMethodChoice::KeyboardInteractive,
                            editor.auth_method,
                            cx,
                        )),
                )
                .when(is_edit && editor.has_credential, |this| {
                    this.child(
                        div()
                            .w_full()
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child("原认证凭据已保存 · 同方式留空保持不变"),
                    )
                })
                .into_any_element()
        } else {
            v_flex()
                .gap(px(4.))
                .p(px(3.))
                .rounded(px(9.))
                .bg(theme::surface_inset())
                .border_1()
                .border_color(theme::hairline_soft())
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(4.))
                        .child(self.auth_chip(AuthMethodChoice::Password, editor.auth_method, cx)),
                )
                .child(
                    div()
                        .px(px(7.))
                        .pb(px(3.))
                        .text_size(px(10.))
                        .text_color(theme::text_faint())
                        .child(match editor.protocol {
                            MachineProtocol::Ftp => {
                                "FTP 仅支持用户名与密码，凭据只保存在本地加密工作区。"
                            }
                            MachineProtocol::Ftps => "FTPS 使用显式 AUTH TLS，仅支持用户名与密码。",
                            MachineProtocol::Telnet => {
                                "Telnet 无固定认证方式：可在会话提示后手动输入，输入不会写入日志。"
                            }
                            MachineProtocol::Ssh => "",
                        }),
                )
                .when(is_edit && editor.has_credential, |this| {
                    this.child(
                        div()
                            .w_full()
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child("原认证凭据已保存 · 密码留空保持不变"),
                    )
                })
                .into_any_element()
        };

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
                    )))
                    .child(div().w(px(190.)).flex_shrink_0().child(form_field(
                        "标签",
                        Input::new(&editor.tags).id("node-form-tags").w_full(),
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
            .child(self.protocol_selector(editor, cx))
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
                    .child(auth_controls),
            );

        form = match editor.auth_method {
            AuthMethodChoice::Password => form.child(form_field(
                match editor.protocol {
                    MachineProtocol::Ssh => "登录密码",
                    MachineProtocol::Ftp | MachineProtocol::Ftps => "登录密码 *",
                    MachineProtocol::Telnet => "登录密码（可选）",
                },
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
                            .child("私钥（OpenSSH / PEM / PuTTY PPK；RSA / ECDSA / Ed25519）"),
                    )
                    .child(Textarea::new(&editor.key_material).w_full())
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child("OpenSSH 用户证书（可选）"),
                    )
                    .child(
                        div()
                            .id("node-form-key-certificate")
                            .w_full()
                            .child(Textarea::new(&editor.key_certificate).w_full())
                            .test_support(),
                    )
                    .child(
                        Input::new(&editor.key_path)
                            .id("node-form-key-path")
                            .w_full(),
                    ),
            ),
            AuthMethodChoice::Agent => form.child(
                div()
                    .id("node-form-agent-hint")
                    .w_full()
                    .child(notice_banner(
                        theme::accent(),
                        IconName::ShieldCheck,
                        "使用本机 SSH Agent 中已加载的身份（包括经 Agent 暴露的 FIDO/安全密钥），不在节点中保存密码或私钥；每个跳板与目标节点独立认证。",
                    ))
                    .test_support(),
            ),
            AuthMethodChoice::KeyboardInteractive => form.child(
                v_flex()
                    .gap(px(6.))
                    .child(form_field(
                        "首选 / 回退密码（可选）",
                        Input::new(&editor.password)
                            .id("node-form-password")
                            .w_full(),
                    ))
                    .child(form_field(
                        "TOTP 密钥（Base32 · 30 秒 / 6 位，可选）",
                        Input::new(&editor.totp_secret)
                            .id("node-form-totp-secret")
                            .w_full(),
                    ))
                    .when(
                        editor.original_auth == AuthMethodChoice::KeyboardInteractive
                            && editor.has_totp_secret,
                        |this| {
                            let clear = editor.clear_totp_secret;
                            this.child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme::text_faint())
                                            .child(if clear {
                                                "保存后将清除已存 TOTP 密钥；填写新密钥可替换。"
                                            } else {
                                                "已保存 TOTP 密钥；留空保持不变。"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("node-form-clear-totp")
                                            .cursor_pointer()
                                            .rounded(px(5.))
                                            .border_1()
                                            .border_color(theme::hairline_strong())
                                            .px(px(7.))
                                            .py(px(3.))
                                            .text_size(px(10.))
                                            .text_color(if clear {
                                                theme::warning()
                                            } else {
                                                theme::text_muted()
                                            })
                                            .hover(|style| style.bg(theme::surface_hover()))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(editor) = this.node_editor.as_mut() {
                                                    editor.clear_totp_secret =
                                                        !editor.clear_totp_secret;
                                                }
                                                cx.notify();
                                            }))
                                            .child(if clear { "取消清除" } else { "清除密钥" })
                                            .test_support(),
                                    ),
                            )
                        },
                    )
                    .child(
                        div()
                            .id("node-form-keyboard-interactive-hint")
                            .w_full()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child("仅保存密码与 TOTP 密钥（不含 HOTP），不保存已生成的动态验证码；后台连接只在严格匹配的无回显提示上自动填充，终端密码/组合提示仍逐轮确认，仅纯 TOTP 提示自动填充，未知提示始终交由终端询问。")
                            .test_support(),
                    ),
            ),
        };

        form = form.child(
            h_flex()
                .items_start()
                .gap(px(10.))
                .when(
                    editor.protocol == MachineProtocol::Ssh
                        && editor.outbound_proxy_mode == orbit_domain::SshOutboundProxyMode::Direct,
                    |this| {
                        this.child(
                            div().flex_1().min_w_0().child(form_field(
                                "跳板机 ProxyJump",
                                Input::new(&editor.proxy_jump)
                                    .id("node-form-proxy")
                                    .w_full(),
                            )),
                        )
                    },
                )
                .child(div().flex_1().min_w_0().child(form_field(
                    "备注",
                    Input::new(&editor.remark).id("node-form-remark").w_full(),
                ))),
        );
        form = form.when(editor.protocol == MachineProtocol::Ssh, |this| {
            this.child(
                h_flex()
                    .items_end()
                    .gap(px(10.))
                    .child(
                        div().flex_1().min_w_0().child(form_field(
                            "保活间隔（秒）",
                            Input::new(&editor.keepalive_interval)
                                .id("node-form-keepalive-interval")
                                .w_full(),
                        )),
                    )
                    .child(
                        div().flex_1().min_w_0().child(form_field(
                            "最大保活次数",
                            Input::new(&editor.keepalive_count)
                                .id("node-form-keepalive-count")
                                .w_full(),
                        )),
                    )
                    .child(
                        div()
                            .id("node-form-identities-only")
                            .w(px(190.))
                            .h(px(32.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(if editor.identities_only {
                                theme::accent().opacity(0.55)
                            } else {
                                theme::hairline_soft()
                            })
                            .bg(if editor.identities_only {
                                theme::accent().opacity(0.10)
                            } else {
                                theme::surface_inset()
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(editor) = this.node_editor.as_mut() {
                                    editor.identities_only = !editor.identities_only;
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_muted())
                                    .child("仅使用指定身份"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(if editor.identities_only {
                                        theme::accent_bright()
                                    } else {
                                        theme::text_faint()
                                    })
                                    .child(if editor.identities_only {
                                        "已开启"
                                    } else {
                                        "关闭"
                                    }),
                            )
                            .test_support(),
                    ),
            )
        });
        form = form.when(editor.protocol == MachineProtocol::Ssh, |this| {
            let mode = editor.outbound_proxy_mode;
            this.child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child("出站代理与 Agent"),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(5.))
                            .child(
                                Button::new("node-form-outbound-proxy-direct")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .disabled(mode == orbit_domain::SshOutboundProxyMode::Direct)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(editor) = this.node_editor.as_mut() {
                                            editor.outbound_proxy_mode =
                                                orbit_domain::SshOutboundProxyMode::Direct;
                                            editor.error = None;
                                        }
                                        let _ = window;
                                        cx.notify();
                                    }))
                                    .label("直连"),
                            )
                            .child(
                                Button::new("node-form-outbound-proxy-socks5")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .disabled(mode == orbit_domain::SshOutboundProxyMode::Socks5)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(editor) = this.node_editor.as_mut() {
                                            editor.outbound_proxy_mode =
                                                orbit_domain::SshOutboundProxyMode::Socks5;
                                            editor.proxy_jump.update(cx, |state, cx| {
                                                state.set_value("", window, cx);
                                            });
                                            editor.error = None;
                                        }
                                        cx.notify();
                                    }))
                                    .label("SOCKS5"),
                            )
                            .child(
                                Button::new("node-form-outbound-proxy-http-connect")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .disabled(
                                        mode == orbit_domain::SshOutboundProxyMode::HttpConnect,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(editor) = this.node_editor.as_mut() {
                                            editor.outbound_proxy_mode =
                                                orbit_domain::SshOutboundProxyMode::HttpConnect;
                                            editor.proxy_jump.update(cx, |state, cx| {
                                                state.set_value("", window, cx);
                                            });
                                            editor.error = None;
                                        }
                                        cx.notify();
                                    }))
                                    .label("HTTP CONNECT"),
                            )
                            .child(
                                Button::new("node-form-outbound-proxy-command")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .disabled(mode == orbit_domain::SshOutboundProxyMode::Command)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(editor) = this.node_editor.as_mut() {
                                            editor.outbound_proxy_mode =
                                                orbit_domain::SshOutboundProxyMode::Command;
                                            editor.proxy_jump.update(cx, |state, cx| {
                                                state.set_value("", window, cx);
                                            });
                                            editor.error = None;
                                        }
                                        cx.notify();
                                    }))
                                    .label("ProxyCommand"),
                            ),
                    )
                    .when(
                        matches!(
                            mode,
                            orbit_domain::SshOutboundProxyMode::Socks5
                                | orbit_domain::SshOutboundProxyMode::HttpConnect
                        ),
                        |this| {
                            this.child(
                                h_flex()
                                    .w_full()
                                    .items_end()
                                    .gap(px(8.))
                                    .child(
                                        div().flex_1().min_w_0().child(form_field(
                                            "代理主机",
                                            Input::new(&editor.outbound_proxy_host)
                                                .id("node-form-outbound-proxy-host")
                                                .w_full(),
                                        )),
                                    )
                                    .child(
                                        div().w(px(130.)).child(form_field(
                                            "代理端口",
                                            Input::new(&editor.outbound_proxy_port)
                                                .id("node-form-outbound-proxy-port")
                                                .w_full(),
                                        )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_end()
                                    .gap(px(8.))
                                    .child(
                                        div().flex_1().min_w_0().child(form_field(
                                            "代理用户名（可选）",
                                            Input::new(&editor.outbound_proxy_username)
                                                .id("node-form-outbound-proxy-username")
                                                .w_full(),
                                        )),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().child(form_field(
                                            "代理密码（可选）",
                                            Input::new(&editor.outbound_proxy_password)
                                                .id("node-form-outbound-proxy-password")
                                                .w_full(),
                                        )),
                                    ),
                            )
                        },
                    )
                    .when(mode == orbit_domain::SshOutboundProxyMode::Command, |this| {
                        this.child(form_field(
                            "ProxyCommand（按空白分词，可用 %h %p %r %% 占位符）",
                            Input::new(&editor.outbound_proxy_command)
                                .id("node-form-outbound-proxy-command")
                                .w_full(),
                        ))
                    })
                    .child(form_field(
                        "IdentityAgent（可选）",
                        Input::new(&editor.identity_agent)
                            .id("node-form-identity-agent")
                            .w_full(),
                    ))
                    .child(
                        div()
                            .id("node-form-forward-agent")
                            .w_full()
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(if editor.forward_agent {
                                theme::accent().opacity(0.55)
                            } else {
                                theme::hairline_soft()
                            })
                            .bg(if editor.forward_agent {
                                theme::accent().opacity(0.10)
                            } else {
                                theme::surface_inset()
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(editor) = this.node_editor.as_mut() {
                                    editor.forward_agent = !editor.forward_agent;
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_muted())
                                    .child("转发本机 SSH Agent"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(if editor.forward_agent {
                                        theme::accent_bright()
                                    } else {
                                        theme::text_faint()
                                    })
                                    .child(if editor.forward_agent {
                                        "已开启"
                                    } else {
                                        "关闭"
                                    }),
                            )
                            .test_support(),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(theme::text_faint())
                            .child("SOCKS5/HTTP 代理与 ProxyCommand 用于直连出站；使用 ProxyJump 时请将代理配置在跳板机节点上。代理密码仅加密保存到节点凭据区，不写入日志或导出目录。"),
                    ),
            )
        });

        let submit_label = if is_edit {
            "保存修改"
        } else {
            "创建节点"
        };
        let footer_hint = if is_edit && editor.protocol == MachineProtocol::Ssh {
            "目标地址或端口变更后，需要重新确认主机密钥"
        } else if is_edit {
            "协议或目标变更后会清除在线状态；非 SSH 节点不使用主机密钥"
        } else {
            "凭据仅保存在本地加密工作区，不会上传"
        };

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(640.))
                    .max_h(px(748.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(10.))
                            .px(px(18.))
                            .py(px(14.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .size(px(34.))
                                    .flex_shrink_0()
                                    .rounded(px(9.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(theme::surface_raised())
                                    .border_1()
                                    .border_color(theme::hairline())
                                    .child(theme::icon(
                                        if is_edit {
                                            IconName::Pencil
                                        } else {
                                            IconName::UserPlus
                                        },
                                        16.,
                                        theme::text_body(),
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
                                            .text_size(px(11.5))
                                            .text_color(theme::text_muted())
                                            .child(subtitle),
                                    ),
                            )
                            .child(
                                Button::new("node-form-pin")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(9.))
                                    .rounded(px(7.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(editor) = this.node_editor.as_mut() {
                                            editor.is_top = !editor.is_top;
                                        }
                                        cx.notify();
                                    }))
                                    .label(if editor.is_top { "已置顶" } else { "置顶" }),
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
                                    .when(
                                        is_edit
                                            && runtime_open
                                            && editor.protocol == MachineProtocol::Ssh
                                            && editor.original_protocol == MachineProtocol::Ssh,
                                        |this| {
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
                                    },
                                    )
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

    pub(super) fn protocol_selector(
        &self,
        editor: &NodeEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let description = match editor.protocol {
            MachineProtocol::Ssh => {
                "标准 SSH / SFTP，支持终端、文件、系统中心、浏览器隧道与远程桌面。"
            }
            MachineProtocol::Ftp => {
                "明文 FTP，仅用于文件工作台；用户名和密码认证，不提供终端或远程管理。"
            }
            MachineProtocol::Ftps => {
                "显式 FTPS（AUTH TLS），仅用于文件工作台；校验 TLS 证书与主机名，不提供终端。"
            }
            MachineProtocol::Telnet => {
                "传统 Telnet 终端会话，协议为明文且不提供文件/远程管理；敏感输入不写入日志。"
            }
        };
        let mut chips = h_flex()
            .w_full()
            .items_center()
            .gap(px(4.))
            .p(px(3.))
            .rounded(px(9.))
            .bg(theme::surface_inset())
            .border_1()
            .border_color(theme::hairline_soft());
        for protocol in [
            MachineProtocol::Ssh,
            MachineProtocol::Ftp,
            MachineProtocol::Ftps,
            MachineProtocol::Telnet,
        ] {
            chips = chips.child(self.protocol_chip(protocol, editor.protocol, cx));
        }
        v_flex()
            .id("node-form-protocol")
            .gap(px(5.))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_medium()
                    .text_color(theme::text_muted())
                    .child("主机协议"),
            )
            .child(chips)
            .child(
                div()
                    .id("node-form-protocol-hint")
                    .text_size(px(10.))
                    .text_color(if editor.protocol == MachineProtocol::Telnet {
                        theme::warning()
                    } else {
                        theme::text_faint()
                    })
                    .child(description)
                    .test_support(),
            )
            .test_support()
            .into_any_element()
    }

    fn protocol_chip(
        &self,
        protocol: MachineProtocol,
        selected: MachineProtocol,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = protocol == selected;
        let icon = match protocol {
            MachineProtocol::Ssh => IconName::ShieldCheck,
            MachineProtocol::Ftp => IconName::FolderOpen,
            MachineProtocol::Ftps => IconName::Lock,
            MachineProtocol::Telnet => IconName::SquareTerminal,
        };
        div()
            .id(format!("node-protocol-{}", protocol.as_str()))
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
            .on_click(cx.listener(move |this, _, window, cx| {
                let Some(editor) = this.node_editor.as_mut() else {
                    return;
                };
                let previous = editor.protocol;
                editor.protocol = protocol;
                editor.auth_method = if protocol == MachineProtocol::Ssh {
                    editor.auth_method
                } else {
                    AuthMethodChoice::Password
                };
                editor.error = None;
                editor.reset_host_key_confirm = false;
                let port_text = editor.port.read(cx).value().trim().to_owned();
                let should_replace_port = port_text.is_empty()
                    || port_text.parse::<u16>().ok() == Some(previous.default_port());
                if should_replace_port {
                    editor.port.update(cx, |state, cx| {
                        state.set_value(protocol.default_port().to_string(), window, cx);
                    });
                }
                if protocol != MachineProtocol::Ssh {
                    editor.proxy_jump.update(cx, |state, cx| {
                        state.set_value("", window, cx);
                    });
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
                    .child(protocol.label()),
            )
            .test_support()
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
            AuthMethodChoice::Agent => IconName::ShieldCheck,
            AuthMethodChoice::KeyboardInteractive => IconName::Lock,
        };
        div()
            .id(match method {
                AuthMethodChoice::Password => "auth-password",
                AuthMethodChoice::Key => "auth-key",
                AuthMethodChoice::Agent => "auth-agent",
                AuthMethodChoice::KeyboardInteractive => "auth-keyboard-interactive",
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
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(440.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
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
    let proxy_jump = if editor.protocol == MachineProtocol::Ssh {
        editor.proxy_jump.read(cx).value().trim().to_owned()
    } else {
        String::new()
    };
    let outbound_proxy_mode = if editor.protocol == MachineProtocol::Ssh {
        editor.outbound_proxy_mode
    } else {
        orbit_domain::SshOutboundProxyMode::Direct
    };
    if outbound_proxy_mode != orbit_domain::SshOutboundProxyMode::Direct && !proxy_jump.is_empty() {
        return Err("出站代理与 ProxyJump 不能同时配置".to_owned());
    }
    let outbound_proxy_host = if editor.protocol == MachineProtocol::Ssh {
        editor
            .outbound_proxy_host
            .read(cx)
            .value()
            .trim()
            .to_owned()
    } else {
        String::new()
    };
    let outbound_proxy_port_text = editor
        .outbound_proxy_port
        .read(cx)
        .value()
        .trim()
        .to_owned();
    let outbound_proxy_port = if outbound_proxy_port_text.is_empty() {
        0
    } else {
        let port = outbound_proxy_port_text
            .parse::<u32>()
            .map_err(|_| "出站代理端口必须是 0-65535 的整数".to_owned())?;
        if port > u32::from(u16::MAX) {
            return Err("出站代理端口必须是 0-65535 的整数".to_owned());
        }
        port
    };
    let outbound_proxy_username = if editor.protocol == MachineProtocol::Ssh {
        editor
            .outbound_proxy_username
            .read(cx)
            .value()
            .trim()
            .to_owned()
    } else {
        String::new()
    };
    let proxy_password = editor.outbound_proxy_password.read(cx).value().to_string();
    let outbound_proxy_password = if outbound_proxy_username.is_empty() {
        Some(SecretString::default())
    } else {
        (!proxy_password.is_empty()).then(|| SecretString::from(proxy_password))
    };
    let outbound_proxy_command = if editor.protocol == MachineProtocol::Ssh {
        editor
            .outbound_proxy_command
            .read(cx)
            .value()
            .trim()
            .to_owned()
    } else {
        String::new()
    };
    let identity_agent = if editor.protocol == MachineProtocol::Ssh {
        editor.identity_agent.read(cx).value().trim().to_owned()
    } else {
        String::new()
    };
    let group = editor.group.read(cx).value().trim().to_owned();
    let remark = editor.remark.read(cx).value().trim().to_owned();
    let tags = editor
        .tags
        .read(cx)
        .value()
        .split([',', '，', ';', '；'])
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let keepalive_interval = editor
        .keepalive_interval
        .read(cx)
        .value()
        .trim()
        .parse::<u32>()
        .map_err(|_| "保活间隔必须是 0-86400 的整数秒".to_owned())?;
    let keepalive_count = editor
        .keepalive_count
        .read(cx)
        .value()
        .trim()
        .parse::<u32>()
        .map_err(|_| "最大保活次数必须是 1-100 的整数".to_owned())?;
    let editing = matches!(editor.mode, NodeEditorMode::Edit { .. });

    let mut auth_value: Option<SecretString> = None;
    let mut key_path: Option<String> = None;
    let mut key_certificate: Option<SecretString> = None;
    let mut totp_secret: Option<SecretString> = None;
    match editor.auth_method {
        AuthMethodChoice::Password => {
            let password = editor.password.read(cx).value().to_string();
            if password.is_empty() {
                let can_keep = editing
                    && editor.original_auth == AuthMethodChoice::Password
                    && editor.has_credential;
                if !can_keep && editor.protocol != MachineProtocol::Telnet {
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
            key_certificate = Some(SecretString::from(
                editor.key_certificate.read(cx).value().to_string(),
            ));
        }
        AuthMethodChoice::Agent => {}
        AuthMethodChoice::KeyboardInteractive => {
            let password = editor.password.read(cx).value().to_string();
            if !password.is_empty() {
                auth_value = Some(SecretString::from(password));
            }
            let secret = editor.totp_secret.read(cx).value().to_string();
            if !secret.trim().is_empty() {
                totp_secret = Some(SecretString::from(secret));
            } else if editor.clear_totp_secret {
                totp_secret = Some(SecretString::default());
            }
        }
    }

    Ok(MachineInput {
        protocol: Some(editor.protocol.as_str().to_owned()),
        name: Some(name),
        host: Some(host),
        port: Some(port),
        user: Some(user),
        auth_method: Some(editor.auth_method.as_auth_method().as_str().to_owned()),
        auth_value,
        key_path,
        key_certificate,
        totp_secret,
        proxy_jump: Some(proxy_jump),
        group_id: Some(group),
        remark: Some(remark),
        tags: Some(tags),
        server_alive_interval: Some(keepalive_interval),
        server_alive_count_max: Some(keepalive_count),
        identities_only: Some(editor.identities_only),
        is_top: Some(editor.is_top),
        outbound_proxy_mode: Some(outbound_proxy_mode.as_str().to_owned()),
        outbound_proxy_host: Some(outbound_proxy_host),
        outbound_proxy_port: Some(outbound_proxy_port),
        outbound_proxy_username: Some(outbound_proxy_username),
        outbound_proxy_password,
        outbound_proxy_command: Some(outbound_proxy_command),
        identity_agent: Some(identity_agent),
        forward_agent: Some(editor.protocol == MachineProtocol::Ssh && editor.forward_agent),
        ..MachineInput::default()
    })
}

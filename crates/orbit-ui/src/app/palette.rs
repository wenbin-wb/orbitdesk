//! 命令面板与全局快捷键。

use super::*;

impl OrbitShell {
    pub(super) fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.is_some() {
            self.close_command_palette(window, cx);
            return;
        }
        if self.node_editor.is_some() || self.delete_confirm.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("输入命令、页面或节点…"));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(palette) = this.command_palette.as_mut() {
                    palette.selected = 0;
                }
                cx.notify();
            }
        });
        let previous_focus = window.focused(cx);
        self.command_palette = Some(CommandPalette {
            input: input.clone(),
            _subscription: subscription,
            previous_focus,
            selected: 0,
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = self.command_palette.take()
            && let Some(focus) = palette.previous_focus
        {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn move_command_palette_selection(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(palette) = self.command_palette.as_ref() else {
            return;
        };
        let query = palette.input.read(cx).value().to_string();
        let current = palette.selected;
        let commands = self.palette_commands(&query);
        if commands.is_empty() {
            return;
        }
        let last = commands.len() - 1;
        let next = if delta > 0 {
            if current >= last { 0 } else { current + 1 }
        } else if current == 0 {
            last
        } else {
            current - 1
        };
        if let Some(palette) = self.command_palette.as_mut() {
            palette.selected = next;
        }
        cx.notify();
    }

    pub(super) fn confirm_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = self.command_palette.as_ref() else {
            return;
        };
        let query = palette.input.read(cx).value().to_string();
        let selected = palette.selected;
        let commands = self.palette_commands(&query);
        let Some(command) = commands
            .get(selected.min(commands.len().saturating_sub(1)))
            .cloned()
        else {
            return;
        };
        self.close_command_palette(window, cx);
        self.execute_palette_action(command.action, window, cx);
    }

    pub(super) fn execute_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PaletteAction::Section(section) => self.enter_section(section, window, cx),
            PaletteAction::SelectNode(index) => self.select_node(index, cx),
            PaletteAction::NewNode => self.open_create_node(window, cx),
            PaletteAction::EditSelected => {
                if let Some(node) = self.model.selected().cloned() {
                    self.open_edit_node(&node, window, cx);
                }
            }
            PaletteAction::DeleteSelected => {
                if let Some(node) = self.model.selected().cloned() {
                    self.request_delete_node(node, cx);
                }
            }
            PaletteAction::OpenTerminal => {
                self.model.select_section(AppSection::Terminal);
                self.open_terminal_for_selected(window, cx);
            }
            PaletteAction::OpenFiles => {
                self.model.select_section(AppSection::Files);
                self.open_files_for_selected(cx);
            }
            PaletteAction::OpenLocalTerminal => self.open_local_terminal(window, cx),
            PaletteAction::OpenLocalTerminalSettings => {
                self.open_local_terminal_settings(window, cx);
            }
            PaletteAction::OpenIntranet => self.open_intranet(window, cx),
            PaletteAction::ProbeHostKey => self.probe_selected_host_key(cx),
            PaletteAction::RefreshWorkspace => self.refresh_model(cx),
            PaletteAction::RefreshFiles => self.refresh_files(cx),
            PaletteAction::RefreshSystem => self.refresh_system(cx),
            PaletteAction::ExportBackup => self.open_backup_export(window, cx),
            PaletteAction::RestoreBackup => self.open_backup_restore(window, cx),
            PaletteAction::PortForwards => self.open_port_forward_dialog(window, cx),
            PaletteAction::Proxies => self.open_proxy_dialog(window, cx),
            PaletteAction::OpenAppLauncher => self.open_app_launcher(window, cx),
            PaletteAction::OpenNotifications => self.open_notification_center(window, cx),
            PaletteAction::OpenDesktopApps => self.open_desktop_apps(window, cx),
            PaletteAction::OpenShortcutHelp => self.open_shortcut_help_focused(window, cx),
            PaletteAction::ToggleSidebar => {
                self.sidebar_collapsed = !self.sidebar_collapsed;
                self.persist_sidebar_collapsed();
                cx.notify();
            }
            PaletteAction::OpenSettings => self.open_settings(window, cx),
        }
    }

    pub(super) fn palette_commands(&self, query: &str) -> Vec<PaletteCommand> {
        let mut commands = Vec::new();
        for section in self.desktop.apps.visible_sections() {
            commands.push(PaletteCommand {
                id: format!("nav-{}", section.id()),
                label: format!("前往 · {}", section.label()),
                detail: section.description().to_owned(),
                action: PaletteAction::Section(section),
            });
        }
        for (index, node) in self.model.nodes.iter().enumerate() {
            commands.push(PaletteCommand {
                id: format!("node-{}", node.id),
                label: format!("切换到节点 · {}", node.name),
                detail: format!(
                    "{} · {} · {}",
                    node.endpoint(),
                    node.protocol.label(),
                    node.status.label()
                ),
                action: PaletteAction::SelectNode(index),
            });
        }
        commands.push(PaletteCommand {
            id: "action-new-node".to_owned(),
            label: "新建主机".to_owned(),
            detail: "打开新建节点表单".to_owned(),
            action: PaletteAction::NewNode,
        });
        commands.push(PaletteCommand {
            id: "action-open-local-terminal".to_owned(),
            label: "打开本地终端".to_owned(),
            detail: "在本机 PTY 中启动 Shell，无需 SSH 节点".to_owned(),
            action: PaletteAction::OpenLocalTerminal,
        });
        commands.push(PaletteCommand {
            id: "action-local-terminal-settings".to_owned(),
            label: "配置本地终端".to_owned(),
            detail: "自定义 Shell、工作目录、参数与环境变量".to_owned(),
            action: PaletteAction::OpenLocalTerminalSettings,
        });
        if let Some(node) = self.model.selected() {
            commands.push(PaletteCommand {
                id: "action-edit-node".to_owned(),
                label: "编辑当前节点".to_owned(),
                detail: node.name.clone(),
                action: PaletteAction::EditSelected,
            });
            commands.push(PaletteCommand {
                id: "action-delete-node".to_owned(),
                label: "删除当前节点".to_owned(),
                detail: node.name.clone(),
                action: PaletteAction::DeleteSelected,
            });
            if node.is_online() && node.supports_terminal() {
                commands.push(PaletteCommand {
                    id: "action-open-terminal".to_owned(),
                    label: "为当前节点打开终端".to_owned(),
                    detail: format!("{} · {}", node.endpoint(), node.protocol.label()),
                    action: PaletteAction::OpenTerminal,
                });
            }
            if node.is_online() && node.supports_files() {
                commands.push(PaletteCommand {
                    id: "action-open-files".to_owned(),
                    label: "为当前节点打开文件工作台".to_owned(),
                    detail: format!("{} · {}", node.endpoint(), node.protocol.label()),
                    action: PaletteAction::OpenFiles,
                });
            }
            if node.is_online() && node.supports_ssh_features() {
                commands.push(PaletteCommand {
                    id: "action-open-intranet".to_owned(),
                    label: "打开服务器内网".to_owned(),
                    detail: node.endpoint(),
                    action: PaletteAction::OpenIntranet,
                });
            }
            if node.supports_ssh_features() {
                commands.push(PaletteCommand {
                    id: "action-probe-host-key".to_owned(),
                    label: "探测当前节点主机密钥".to_owned(),
                    detail: node.endpoint(),
                    action: PaletteAction::ProbeHostKey,
                });
            }
        }
        commands.push(PaletteCommand {
            id: "action-refresh-workspace".to_owned(),
            label: "刷新工作区".to_owned(),
            detail: "重新读取节点列表".to_owned(),
            action: PaletteAction::RefreshWorkspace,
        });
        commands.push(PaletteCommand {
            id: "action-toggle-sidebar".to_owned(),
            label: "切换侧栏折叠".to_owned(),
            detail: "折叠或展开左侧导航".to_owned(),
            action: PaletteAction::ToggleSidebar,
        });
        commands.push(PaletteCommand {
            id: "action-open-app-launcher".to_owned(),
            label: "打开应用启动台".to_owned(),
            detail: "搜索并切换到可见应用；支持最近使用标记".to_owned(),
            action: PaletteAction::OpenAppLauncher,
        });
        commands.push(PaletteCommand {
            id: "action-open-notifications".to_owned(),
            label: "打开通知中心".to_owned(),
            detail: format!(
                "{} 条未读 · 免打扰{}",
                self.desktop.unread_notification_count(),
                if self.desktop.notification_policy.do_not_disturb {
                    "已开启"
                } else {
                    "未开启"
                }
            ),
            action: PaletteAction::OpenNotifications,
        });
        commands.push(PaletteCommand {
            id: "action-manage-apps".to_owned(),
            label: "管理应用与 Dock".to_owned(),
            detail: "固定、隐藏、恢复并排序内置应用".to_owned(),
            action: PaletteAction::OpenDesktopApps,
        });
        commands.push(PaletteCommand {
            id: "action-shortcut-help".to_owned(),
            label: "查看快捷键".to_owned(),
            detail: "命令面板、启动台、通知中心与终端快捷键".to_owned(),
            action: PaletteAction::OpenShortcutHelp,
        });
        commands.push(PaletteCommand {
            id: "action-open-settings".to_owned(),
            label: "打开设置".to_owned(),
            detail: "界面、终端与监控偏好".to_owned(),
            action: PaletteAction::OpenSettings,
        });
        if self.is_runtime_open() {
            commands.push(PaletteCommand {
                id: "action-export-backup".to_owned(),
                label: "导出加密备份".to_owned(),
                detail: "保存数据库、密钥文件与 known_hosts 的加密快照".to_owned(),
                action: PaletteAction::ExportBackup,
            });
            commands.push(PaletteCommand {
                id: "action-restore-backup".to_owned(),
                label: "恢复加密备份".to_owned(),
                detail: "恢复前自动保存工作区快照并支持失败回滚".to_owned(),
                action: PaletteAction::RestoreBackup,
            });
            commands.push(PaletteCommand {
                id: "action-port-forwards".to_owned(),
                label: "管理本地端口转发".to_owned(),
                detail: "仅监听 127.0.0.1，经 SSH direct-tcpip 访问远端服务".to_owned(),
                action: PaletteAction::PortForwards,
            });
            commands.push(PaletteCommand {
                id: "action-proxies".to_owned(),
                label: "管理 SOCKS / HTTP 代理".to_owned(),
                detail: "本地动态代理与远端回环 SOCKS，经当前节点 SSH 隧道转发".to_owned(),
                action: PaletteAction::Proxies,
            });
        }
        if self.file_browser.is_some() {
            commands.push(PaletteCommand {
                id: "action-refresh-files".to_owned(),
                label: "刷新文件目录".to_owned(),
                detail: self
                    .file_browser
                    .as_ref()
                    .map(|browser| browser.path.clone())
                    .unwrap_or_default(),
                action: PaletteAction::RefreshFiles,
            });
        }
        if self.system_state.is_some() {
            commands.push(PaletteCommand {
                id: "action-refresh-system".to_owned(),
                label: "刷新系统信息".to_owned(),
                detail: "重新执行只读系统盘点".to_owned(),
                action: PaletteAction::RefreshSystem,
            });
        }
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return commands;
        }
        commands
            .into_iter()
            .filter(|command| {
                command.label.to_lowercase().contains(&needle)
                    || command.detail.to_lowercase().contains(&needle)
            })
            .collect()
    }

    pub(super) fn command_palette_overlay(
        &self,
        palette: &CommandPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = palette.input.read(cx).value().to_string();
        let commands = self.palette_commands(&query);
        let empty = commands.is_empty();
        let selected = palette.selected.min(commands.len().saturating_sub(1));
        let rows = commands
            .iter()
            .enumerate()
            .map(|(index, command)| {
                let active = index == selected;
                div()
                    .id(format!("palette-command-{}", command.id))
                    .w_full()
                    .h(px(36.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(8.))
                    .bg(if active {
                        theme::surface_hover()
                    } else {
                        theme::transparent()
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_raised()))
                    .on_click(cx.listener({
                        let action = command.action;
                        move |this, _, window, cx| {
                            this.close_command_palette(window, cx);
                            this.execute_palette_action(action, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_medium()
                            .text_color(if active {
                                theme::text_strong()
                            } else {
                                theme::text_body()
                            })
                            .child(command.label.clone()),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(command.detail.clone()),
                    )
                    .test_support()
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        div()
            .id("command-palette-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(96.))
            .bg(theme::hex(0x05080CD0))
            .key_context("Palette")
            .on_action(cx.listener(|this, _: &PaletteCancel, window, cx| {
                this.close_command_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &PaletteConfirm, window, cx| {
                this.confirm_command_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &PaletteSelectNext, _window, cx| {
                this.move_command_palette_selection(1, cx);
            }))
            .on_action(cx.listener(|this, _: &PaletteSelectPrevious, _window, cx| {
                this.move_command_palette_selection(-1, cx);
            }))
            .child(
                v_flex()
                    .id("command-palette")
                    .w(px(560.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .test_support()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(14.))
                            .py(px(10.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(theme::icon(IconName::Search, 14., theme::text_muted()))
                            .child(Input::new(&palette.input).id("palette-input").w_full())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("Esc · ↑↓ · Enter"),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("palette-results")
                            .w_full()
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .p(px(6.))
                            .gap(px(1.))
                            .when(empty, |this| {
                                this.child(
                                    v_flex()
                                        .w_full()
                                        .py(px(28.))
                                        .items_center()
                                        .gap(px(6.))
                                        .child(theme::icon(
                                            IconName::Search,
                                            18.,
                                            theme::text_faint(),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(theme::text_muted())
                                                .child("没有匹配的命令"),
                                        ),
                                )
                            })
                            .children(rows)
                            .test_support(),
                    ),
            )
            .into_any_element()
    }
}

pub(super) fn bind_command_keys(cx: &mut App) {
    use gpui_kit::component::input::{
        CopyLineDown, CopyLineUp, DeleteLine, MoveLineDown, MoveLineUp,
    };

    #[cfg(target_os = "macos")]
    let primary_palette_shortcut = "cmd-k";
    #[cfg(not(target_os = "macos"))]
    let primary_palette_shortcut = "ctrl-k";
    #[cfg(target_os = "macos")]
    let primary_launcher_shortcut = "cmd-shift-space";
    #[cfg(not(target_os = "macos"))]
    let primary_launcher_shortcut = "ctrl-shift-space";
    #[cfg(target_os = "macos")]
    let primary_notification_shortcut = "cmd-shift-n";
    #[cfg(not(target_os = "macos"))]
    let primary_notification_shortcut = "ctrl-shift-n";
    #[cfg(target_os = "macos")]
    let primary_shortcut_help = "cmd-shift-h";
    #[cfg(not(target_os = "macos"))]
    let primary_shortcut_help = "ctrl-shift-h";
    cx.bind_keys([
        KeyBinding::new(
            primary_palette_shortcut,
            OpenCommandPalette,
            Some("OrbitShell && !Terminal"),
        ),
        KeyBinding::new(
            "ctrl-shift-p",
            OpenCommandPalette,
            Some("OrbitShell && !Terminal"),
        ),
        KeyBinding::new("escape", PaletteCancel, Some("Palette > Input")),
        KeyBinding::new("enter", PaletteConfirm, Some("Palette > Input")),
        KeyBinding::new("down", PaletteSelectNext, Some("Palette > Input")),
        KeyBinding::new("up", PaletteSelectPrevious, Some("Palette > Input")),
        KeyBinding::new("ctrl-n", PaletteSelectNext, Some("Palette > Input")),
        KeyBinding::new("ctrl-p", PaletteSelectPrevious, Some("Palette > Input")),
        KeyBinding::new("escape", PaletteCancel, Some("Palette")),
        KeyBinding::new("enter", PaletteConfirm, Some("Palette")),
        KeyBinding::new("down", PaletteSelectNext, Some("Palette")),
        KeyBinding::new("up", PaletteSelectPrevious, Some("Palette")),
        KeyBinding::new("ctrl-n", PaletteSelectNext, Some("Palette")),
        KeyBinding::new("ctrl-p", PaletteSelectPrevious, Some("Palette")),
        KeyBinding::new(
            primary_launcher_shortcut,
            OpenAppLauncher,
            Some("OrbitShell"),
        ),
        KeyBinding::new(
            primary_notification_shortcut,
            OpenNotificationCenter,
            Some("OrbitShell"),
        ),
        KeyBinding::new(primary_shortcut_help, OpenShortcutHelp, Some("OrbitShell")),
        KeyBinding::new(
            "f1",
            OpenShortcutHelp,
            Some("OrbitShell && !Terminal && !Input"),
        ),
        KeyBinding::new("escape", AppLauncherCancel, Some("AppLauncher > Input")),
        KeyBinding::new("enter", AppLauncherConfirm, Some("AppLauncher > Input")),
        KeyBinding::new("down", AppLauncherSelectNext, Some("AppLauncher > Input")),
        KeyBinding::new("up", AppLauncherSelectPrevious, Some("AppLauncher > Input")),
        KeyBinding::new("ctrl-n", AppLauncherSelectNext, Some("AppLauncher > Input")),
        KeyBinding::new(
            "ctrl-p",
            AppLauncherSelectPrevious,
            Some("AppLauncher > Input"),
        ),
        KeyBinding::new("escape", AppLauncherCancel, Some("AppLauncher")),
        KeyBinding::new("enter", AppLauncherConfirm, Some("AppLauncher")),
        KeyBinding::new("down", AppLauncherSelectNext, Some("AppLauncher")),
        KeyBinding::new("up", AppLauncherSelectPrevious, Some("AppLauncher")),
        KeyBinding::new("ctrl-n", AppLauncherSelectNext, Some("AppLauncher")),
        KeyBinding::new("ctrl-p", AppLauncherSelectPrevious, Some("AppLauncher")),
        KeyBinding::new("escape", DesktopOverlayClose, Some("DesktopApps")),
        KeyBinding::new("escape", DesktopOverlayClose, Some("NotificationCenter")),
        KeyBinding::new("escape", DesktopOverlayClose, Some("ShortcutHelp")),
    ]);
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-up", MoveLineUp, Some("Input")),
        KeyBinding::new("ctrl-shift-down", MoveLineDown, Some("Input")),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([KeyBinding::new(
        "cmd-b",
        ToggleSidebar,
        Some("OrbitShell && !Input && !Terminal"),
    )]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([KeyBinding::new(
        "ctrl-shift-b",
        ToggleSidebar,
        Some("OrbitShell && !Input && !Terminal"),
    )]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-alt-shift-up", CopyLineUp, Some("Input")),
        KeyBinding::new("cmd-shift-d", CopyLineDown, Some("Input")),
        KeyBinding::new("cmd-shift-k", DeleteLine, Some("Input")),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-alt-shift-up", CopyLineUp, Some("Input")),
        KeyBinding::new("ctrl-shift-d", CopyLineDown, Some("Input")),
        KeyBinding::new("ctrl-shift-k", DeleteLine, Some("Input")),
    ]);
}

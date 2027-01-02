//! 主机视图：分组主机列表、顶部搜索与选中主机操作条。

use super::*;
use orbit_domain::{HostCatalogDocument, HostCatalogExportFormat, export_openssh_config};

pub(super) struct IntranetDialog {
    pub(super) node_id: String,
    pub(super) node_name: String,
    pub(super) endpoint: String,
    pub(super) url: Entity<InputState>,
    pub(super) error: Option<String>,
    pub(super) busy: bool,
}

impl OrbitShell {
    pub(super) fn open_intranet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let action = self.model.prepare_intranet_open();
        let BrowserAction::Ready { node_id, endpoint } = action else {
            cx.notify();
            return;
        };
        let node_name = self
            .model
            .selected()
            .map(|node| node.name.clone())
            .unwrap_or_else(|| endpoint.clone());
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("服务器内网地址，例如 grafana:3000 或 http://127.0.0.1:8080")
        });
        url.update(cx, |state, cx| {
            state.set_value("http://127.0.0.1", window, cx);
            state.focus(window, cx);
        });
        self.command_palette = None;
        self.backup_dialog = None;
        self.forward_dialog = None;
        self.system_action = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.settings_open = false;
        self.intranet_dialog = Some(IntranetDialog {
            node_id,
            node_name,
            endpoint,
            url,
            error: None,
            busy: false,
        });
        self.model.activity = "输入服务器内网地址；浏览器将只通过当前节点 SSH 隧道访问".to_owned();
        cx.notify();
    }

    pub(super) fn close_intranet_dialog(&mut self, cx: &mut Context<Self>) {
        if self
            .intranet_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.busy)
        {
            return;
        }
        self.intranet_dialog = None;
        cx.notify();
    }

    pub(super) fn confirm_intranet_open(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.intranet_dialog.as_ref() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let node_id = dialog.node_id.clone();
        let endpoint = dialog.endpoint.clone();
        let url = dialog.url.read(cx).value().trim().to_owned();
        if let Err(error) = validate_intranet_url(&url) {
            self.set_intranet_error(error, cx);
            return;
        }
        if let Some(dialog) = self.intranet_dialog.as_mut() {
            dialog.busy = true;
            dialog.error = None;
        }
        self.model.activity = format!("正在经 {endpoint} 建立 SSH SOCKS 并打开 {url}…");
        cx.notify();

        let runtime = match &self.binding {
            RuntimeBinding::Open { runtime } => runtime.clone(),
            RuntimeBinding::Demo => {
                self.intranet_dialog = None;
                self.model.activity =
                    format!("预览模式已校验内网地址：{url}（真实工作区会通过 {endpoint} 打开）");
                cx.notify();
                return;
            }
            RuntimeBinding::Locked { .. } | RuntimeBinding::Failed { .. } => {
                self.set_intranet_error("工作区当前不可用，无法打开服务器内网".to_owned(), cx);
                return;
            }
        };

        let task = cx
            .background_executor()
            .spawn(async move { runtime.open_browser_blocking(&node_id, &url) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(opened) => {
                        this.intranet_dialog = None;
                        this.model.activity = if opened.reused {
                            format!("{} 已在本机 {} 中打开", endpoint, opened.browser_name)
                        } else {
                            format!(
                                "已通过 {} 在本机 {} 中打开服务器内网",
                                endpoint, opened.browser_name
                            )
                        };
                    }
                    Err(error) => {
                        this.model.last_browser_action = None;
                        let message = format!("无法打开服务器内网 ({}): {error}", error.code());
                        if let Some(dialog) = this.intranet_dialog.as_mut() {
                            dialog.busy = false;
                            dialog.error = Some(message.clone());
                        }
                        this.model.activity = message;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_intranet_error(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(dialog) = self.intranet_dialog.as_mut() {
            dialog.busy = false;
            dialog.error = Some(error);
        }
        cx.notify();
    }

    pub(super) fn intranet_dialog_overlay(
        &self,
        dialog: &IntranetDialog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("intranet-dialog")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(540.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(11.))
                            .px(px(18.))
                            .py(px(16.))
                            .border_b_1()
                            .border_color(theme::hairline_soft())
                            .child(icon_tile(IconName::Globe, theme::accent(), 36.))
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
                                            .child("打开服务器内网"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(format!("{} · {}", dialog.node_name, dialog.endpoint)),
                                    ),
                            )
                            .child(
                                Button::new("intranet-close")
                                    .ghost()
                                    .h(px(28.))
                                    .px(px(8.))
                                    .rounded(px(7.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_intranet_dialog(cx);
                                    }))
                                    .child(theme::icon(IconName::X, 14., theme::text_muted())),
                            ),
                    )
                    .child(
                        v_flex()
                            .p(px(18.))
                            .gap(px(11.))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme::text_body())
                                    .child("目标地址"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .child(Input::new(&dialog.url).id("intranet-url").w_full()),
                            )
                            .child(
                                notice_banner(
                                    theme::accent(),
                                    IconName::ShieldCheck,
                                    "域名解析与连接只走当前节点的 SSH SOCKS 隧道，不会修改系统全局代理。",
                                ),
                            )
                            .when_some(dialog.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .id("intranet-error")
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
                            .px(px(18.))
                            .py(px(14.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                Button::new("intranet-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_intranet_dialog(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("intranet-open")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(13.))
                                    .rounded(px(8.))
                                    .disabled(dialog.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_intranet_open(cx);
                                    }))
                                    .label(if dialog.busy {
                                        "正在打开…"
                                    } else {
                                        "打开内网页面"
                                    }),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn probe_selected_host_key(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
        if !node.supports_ssh_features() {
            self.pending_host_key = None;
            self.host_key_error = Some(format!(
                "{} 节点使用 {}，不支持 SSH 主机密钥探测与固定",
                node.name,
                node.protocol.label()
            ));
            self.model.activity = self.host_key_error.clone().unwrap_or_default();
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let machine_id = node.id.clone();
        let task_machine_id = machine_id.clone();
        self.host_key_error = None;
        self.model.activity = format!("正在探测 {} 的 SSH 主机密钥…", node.endpoint());
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { runtime.probe_host_key_blocking(&task_machine_id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(probe) => {
                        this.host_key_error = None;
                        this.model.activity =
                            format!("已探测主机密钥 {}，请确认指纹后固定", probe.fingerprint);
                        this.pending_host_key = Some((machine_id.clone(), probe));
                    }
                    Err(error) => {
                        this.pending_host_key = None;
                        this.host_key_error =
                            Some(format!("主机密钥探测失败 ({}): {error}", error.code()));
                        this.model.activity = "主机密钥探测失败".to_owned();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn trust_pending_host_key(&mut self, cx: &mut Context<Self>) {
        let Some((machine_id, probe)) = self.pending_host_key.clone() else {
            return;
        };
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        self.host_key_error = None;
        self.model.activity = format!("正在固定主机指纹 {}…", probe.fingerprint);
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { runtime.trust_host_key_blocking(&machine_id, &probe) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(machine) => {
                        this.pending_host_key = None;
                        this.host_key_error = None;
                        this.refresh_model(cx);
                        this.model.activity = format!("已固定 {} 的 SSH 主机指纹", machine.host);
                    }
                    Err(error) => {
                        this.host_key_error =
                            Some(format!("固定主机指纹失败 ({}): {error}", error.code()));
                        this.model.activity = "固定主机指纹失败".to_owned();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn cancel_pending_host_key(&mut self, cx: &mut Context<Self>) {
        self.pending_host_key = None;
        self.host_key_error = None;
        self.model.activity = "已取消固定主机指纹".to_owned();
        cx.notify();
    }

    pub(super) fn import_host_catalog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            self.model.activity = "只有已解锁的本地工作区可以导入主机目录".to_owned();
            cx.notify();
            return;
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 OpenSSH config、JSON 或 CSV 主机目录".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let result = (|| -> Result<String, String> {
                let content = std::fs::read_to_string(&path)
                    .map_err(|error| format!("读取主机目录失败：{error}"))?;
                let format = host_catalog_format_for_path(&path, &content);
                let entries = orbit_domain::import_catalog(format, &content)
                    .map_err(|error| format!("解析主机目录失败：{error}"))?;
                let existing = runtime
                    .list_nodes_blocking()
                    .map_err(|error| format!("读取现有主机失败：{error}"))?;
                let mut seen = existing
                    .iter()
                    .map(|machine| {
                        (
                            machine.host.to_ascii_lowercase(),
                            machine.port,
                            machine.user.to_ascii_lowercase(),
                        )
                    })
                    .collect::<Vec<_>>();
                let mut imported = 0usize;
                let mut skipped = 0usize;
                let mut failures = Vec::new();
                for entry in entries {
                    let key = (
                        entry.host.to_ascii_lowercase(),
                        entry.port,
                        entry.user.to_ascii_lowercase(),
                    );
                    let duplicate = seen.contains(&key);
                    if duplicate {
                        skipped += 1;
                        continue;
                    }
                    let input = entry
                        .to_machine_input()
                        .map_err(|error| format!("主机 {} 校验失败：{error}", entry.name))?;
                    match runtime.create_node_blocking(input) {
                        Ok(_) => {
                            imported += 1;
                            seen.push(key);
                        }
                        Err(error) => failures.push(format!("{}：{error}", entry.name)),
                    }
                }
                Ok(format!(
                    "已导入 {imported} 台主机，跳过 {skipped} 台重复项{}",
                    if failures.is_empty() {
                        String::new()
                    } else {
                        format!("，{} 台失败（{}）", failures.len(), failures[0])
                    }
                ))
            })();
            let _ = cx.update(|_window, app| {
                let _ = this.update(app, |shell, cx| {
                    match result {
                        Ok(message) => {
                            shell.model = model_from_runtime(&runtime);
                            shell.node_group_filter = None;
                            shell.model.activity = message;
                        }
                        Err(message) => shell.model.activity = message,
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn export_host_catalog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            self.model.activity = "只有已解锁的本地工作区可以导出主机目录".to_owned();
            cx.notify();
            return;
        };
        let directory = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let receiver = cx.prompt_for_new_path(&directory, Some("orbitdesk-hosts.ssh"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let result = (|| -> Result<String, String> {
                let machines = runtime
                    .list_nodes_blocking()
                    .map_err(|error| format!("读取主机失败：{error}"))?;
                let document = HostCatalogDocument::from_public_machines(&machines);
                let format = host_catalog_format_for_path(&path, "");
                let content = match format {
                    HostCatalogExportFormat::Json => document.to_json(),
                    HostCatalogExportFormat::Csv => document.to_csv(),
                    HostCatalogExportFormat::OpenSsh => export_openssh_config(&document.hosts),
                }
                .map_err(|error| format!("生成主机目录失败：{error}"))?;
                std::fs::write(&path, content.as_bytes())
                    .map_err(|error| format!("写入主机目录失败：{error}"))?;
                Ok(format!(
                    "已导出 {} 台主机（{}，不含密码和私钥）到 {}",
                    machines.len(),
                    format.as_str(),
                    path.display()
                ))
            })();
            let _ = cx.update(|_window, app| {
                let _ = this.update(app, |shell, cx| {
                    shell.model.activity = match result {
                        Ok(message) => message,
                        Err(message) => message,
                    };
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn check_selected_node(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let node_id = node.id.clone();
        let task_id = node_id.clone();
        self.model.activity = format!(
            "正在通过 {} 检测 {}…",
            node.protocol.label(),
            node.endpoint()
        );
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { runtime.check_node_blocking(&task_id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(machine) => {
                        this.refresh_model(cx);
                        this.model.activity = if machine.online {
                            format!(
                                "{} 连接成功{}",
                                machine.host,
                                machine
                                    .latency_ms
                                    .map(|value| format!(" · {value} ms"))
                                    .unwrap_or_default()
                            )
                        } else {
                            format!(
                                "{} 检测失败：{}",
                                machine.host,
                                if machine.refresh_error.is_empty() {
                                    "连接失败"
                                } else {
                                    machine.refresh_error.as_str()
                                }
                            )
                        };
                    }
                    Err(error) => {
                        this.model.activity = format!("节点检测失败 ({}): {error}", error.code());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn fleet_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected().cloned();
        let selected_can_terminal = selected
            .as_ref()
            .is_some_and(|node| node.is_online() && node.supports_terminal());
        let query = self.search_query(cx);
        let group_names = group_names(&self.model.nodes);
        let groups = self.visible_groups(&group_names, &query);
        let stats = match self.model.average_latency_ms() {
            Some(value) => format!(
                "{} 在线 · {} 需关注 · 平均 {value} ms",
                self.model.online_count(),
                self.model.offline_count()
            ),
            None => format!(
                "{} 在线 · {} 需关注",
                self.model.online_count(),
                self.model.offline_count()
            ),
        };

        v_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .bg(theme::canvas())
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px(px(24.))
                    .pt(px(16.))
                    .pb(px(14.))
                    .gap(px(14.))
                    .child(self.hosts_toolbar(selected_can_terminal, cx))
                    .child(self.hosts_filter_bar(&group_names, &stats, cx))
                    .when_some(
                        selected
                            .as_ref()
                            .filter(|node| !node.supports_ssh_features())
                            .map(protocol_gate_banner),
                        |this, banner| this.child(banner),
                    )
                    .child(self.hosts_list(&groups, cx)),
            )
            .when_some(self.host_key_toast(selected.as_ref(), cx), |this, toast| {
                this.child(toast)
            })
            .into_any_element()
    }

    pub(super) fn search_query(&self, cx: &App) -> String {
        self.search_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default()
    }

    pub(super) fn visible_groups<'a>(
        &'a self,
        group_names: &[String],
        query: &str,
    ) -> Vec<HostGroup<'a>> {
        let mut groups = Vec::new();
        for (order, name) in group_names.iter().enumerate() {
            if let Some(filter) = &self.node_group_filter
                && filter != name
            {
                continue;
            }
            let mut nodes = self
                .model
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, node)| {
                    node_group_label(node) == *name && node_matches_query(node, query)
                })
                .collect::<Vec<_>>();
            nodes.sort_by_key(|(index, node)| (!node.is_top, node.position, *index));
            if !nodes.is_empty() {
                groups.push((order, name.clone(), nodes));
            }
        }
        groups
    }

    pub(super) fn hosts_toolbar(&self, can_connect: bool, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_shrink_0()
            .h(px(36.))
            .items_center()
            .gap(px(10.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w(px(180.)).max_w(px(520.)).when_some(
                        self.search_input.as_ref(),
                        |this, input| {
                            this.child(
                                h_flex()
                                    .h(px(36.))
                                    .w_full()
                                    .items_center()
                                    .gap(px(8.))
                                    .px(px(12.))
                                    .rounded(px(10.))
                                    .border_1()
                                    .border_color(theme::hairline_soft())
                                    .bg(theme::input_bg())
                                    .child(theme::icon(IconName::Search, 15., theme::text_faint()))
                                    .child(
                                        Input::new(input)
                                            .id("node-search")
                                            .bordered(false)
                                            .appearance(false)
                                            .h(px(26.))
                                            .w_full(),
                                    ),
                            )
                        },
                    ))
                    .child(
                        Button::new("quick-connect")
                            .secondary()
                            .h(px(36.))
                            .px(px(16.))
                            .rounded(px(10.))
                            .disabled(!can_connect)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.model.select_section(AppSection::Terminal);
                                this.open_terminal_for_selected(window, cx);
                                cx.notify();
                            }))
                            .label("连接"),
                    ),
            )
            .child(
                Button::new("export-hosts")
                    .secondary()
                    .h(px(36.))
                    .px(px(11.))
                    .rounded(px(10.))
                    .tooltip("导出主机目录（OpenSSH / JSON / CSV，不含凭据）")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.export_host_catalog(window, cx);
                    }))
                    .child(theme::icon(IconName::Upload, 14., theme::text_body())),
            )
            .child(
                Button::new("import-hosts")
                    .secondary()
                    .h(px(36.))
                    .px(px(14.))
                    .rounded(px(10.))
                    .tooltip("从 OpenSSH config、JSON 或 CSV 导入主机")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.import_host_catalog(window, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::Download, 14., theme::text_body()))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child("导入"),
                            ),
                    ),
            )
            .child(
                Button::new("new-node")
                    .primary()
                    .h(px(36.))
                    .px(px(14.))
                    .rounded(px(10.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_create_node(window, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::Plus, 14., theme::primary_ink()))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_semibold()
                                    .text_color(theme::primary_ink())
                                    .child("新建主机"),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn hosts_filter_bar(
        &self,
        group_names: &[String],
        stats: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .flex_shrink_0()
            .h(px(28.))
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(self.group_chip(None, "全部", self.model.nodes.len(), cx))
                    .children(group_names.iter().enumerate().map(|(order, name)| {
                        let count = self
                            .model
                            .nodes
                            .iter()
                            .filter(|node| node_group_label(node) == *name)
                            .count();
                        self.group_chip(Some(order), name, count, cx)
                    })),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .text_color(theme::text_faint())
                            .child(stats.to_owned()),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                view_toggle_button(
                                    "host-view-list",
                                    IconName::List,
                                    self.host_view == HostViewMode::List,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.host_view = HostViewMode::List;
                                    cx.notify();
                                }))
                                .test_support(),
                            )
                            .child(
                                view_toggle_button(
                                    "host-view-grid",
                                    IconName::LayoutGrid,
                                    self.host_view == HostViewMode::Grid,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.host_view = HostViewMode::Grid;
                                    cx.notify();
                                }))
                                .test_support(),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn group_chip(
        &self,
        order: Option<usize>,
        label: &str,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = match order {
            None => self.node_group_filter.is_none(),
            Some(_) => self.node_group_filter.as_deref() == Some(label),
        };
        let filter_value = order.map(|_| label.to_owned());
        div()
            .id(match order {
                None => "filter-all".to_owned(),
                Some(order) => format!("filter-group-{order}"),
            })
            .h(px(28.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .bg(if active {
                theme::surface_hover()
            } else {
                theme::transparent()
            })
            .cursor_pointer()
            .hover(|style| style.bg(theme::surface_raised()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.node_group_filter = filter_value.clone();
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(if active {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(if active {
                        theme::text_body()
                    } else {
                        theme::text_faint()
                    })
                    .child(count.to_string()),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn hosts_list(
        &self,
        groups: &[HostGroup<'_>],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let empty = groups.iter().all(|(_, _, nodes)| nodes.is_empty());
        v_flex()
            .id("node-list")
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .gap(px(10.))
            .overflow_y_scroll()
            .when(empty, |this| this.child(self.empty_nodes()))
            .children(groups.iter().map(|(order, name, nodes)| {
                let color = theme::group_color(*order);
                let body = if self.host_view == HostViewMode::Grid {
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap(px(8.))
                        .children(
                            nodes
                                .iter()
                                .map(|(index, node)| self.node_card(*index, node, color, cx)),
                        )
                        .into_any_element()
                } else {
                    v_flex()
                        .w_full()
                        .gap(px(4.))
                        .children(
                            nodes
                                .iter()
                                .map(|(index, node)| self.node_row(*index, node, color, cx)),
                        )
                        .into_any_element()
                };
                v_flex()
                    .flex_shrink_0()
                    .w_full()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .h(px(30.))
                            .px(px(2.))
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::ChevronDown, 14., theme::text_faint()))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_semibold()
                                    .text_color(theme::text_body())
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme::text_faint())
                                    .child(format!("({})", nodes.len())),
                            ),
                    )
                    .child(body)
            }))
            .into_any_element()
    }

    pub(super) fn empty_nodes(&self) -> AnyElement {
        v_flex()
            .w_full()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .py(px(64.))
            .child(
                div()
                    .size(px(44.))
                    .rounded(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::hairline())
                    .child(theme::icon(IconName::Server, 18., theme::text_faint())),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_medium()
                    .text_color(theme::text_body())
                    .child(if self.model.nodes.is_empty() {
                        "还没有主机"
                    } else {
                        "没有匹配的主机"
                    }),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::text_faint())
                    .child(if self.model.nodes.is_empty() {
                        "通过“新建主机”接入第一台服务器"
                    } else {
                        "切换筛选条件查看其他主机"
                    }),
            )
            .into_any_element()
    }

    pub(super) fn node_row(
        &self,
        index: usize,
        node: &NodeSummary,
        group_color: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.model.selected_node == Some(index);
        let status = status_color(node.status);
        let user = if node.user.trim().is_empty() {
            "root"
        } else {
            node.user.trim()
        };
        let address = if node.port == 22 {
            node.host.clone()
        } else {
            format!("{}:{}", node.host, node.port)
        };
        let tags = host_tags(node);
        let selected_bg = theme::mix(theme::hex(0x323B49FF), group_color, 0.24);
        let selected_hover_bg = theme::mix(theme::hex(0x3A4556FF), group_color, 0.26);

        let trailing = if selected {
            h_flex()
                .w(px(244.))
                .flex_shrink_0()
                .items_center()
                .child(self.node_inline_actions(node, cx))
                .into_any_element()
        } else {
            h_flex()
                .w(px(244.))
                .flex_shrink_0()
                .items_center()
                .gap(px(6.))
                .children(tags.into_iter().map(|tag| {
                    div()
                        .max_w(px(104.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(6.))
                        .bg(theme::surface().opacity(0.62))
                        .text_size(px(11.5))
                        .text_color(theme::text_body())
                        .child(tag)
                }))
                .into_any_element()
        };

        div()
            .id(format!("node-{}", node.id))
            .relative()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(if selected {
                selected_bg
            } else {
                group_color.opacity(0.08)
            })
            .cursor_pointer()
            .hover(move |style| {
                style.bg(if selected {
                    selected_hover_bg
                } else {
                    group_color.opacity(0.14)
                })
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_node(index, cx);
            }))
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .bottom(px(0.))
                    .w(px(3.))
                    .bg(group_color),
            )
            .child(
                h_flex()
                    .size_full()
                    .pl(px(20.))
                    .pr(px(18.))
                    .items_center()
                    .gap(px(14.))
                    .child(
                        div()
                            .size(px(18.))
                            .flex_shrink_0()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if selected {
                                group_color
                            } else {
                                theme::hairline_strong()
                            })
                            .bg(if selected {
                                group_color
                            } else {
                                theme::transparent()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(selected, |this| {
                                this.child(theme::icon(IconName::Check, 12., theme::primary_ink()))
                            }),
                    )
                    .child(
                        div()
                            .size(px(40.))
                            .flex_shrink_0()
                            .rounded(px(999.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(group_color)
                            .child(theme::icon(IconName::Server, 19., theme::accent_bright())),
                    )
                    .child(
                        v_flex()
                            .w(px(230.))
                            .min_w(px(140.))
                            .flex_shrink_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .min_w(px(0.))
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .min_w(px(0.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(node.name.clone()),
                                    )
                                    .child(protocol_badge(node))
                                    .when(node.is_top, |this| {
                                        this.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(theme::accent().opacity(0.14))
                                                .text_size(px(9.5))
                                                .text_color(theme::accent_bright())
                                                .child("置顶"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(13.))
                                    .text_color(theme::text_muted())
                                    .child(user.to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(90.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(14.))
                            .text_color(theme::text_body())
                            .child(address),
                    )
                    .child(trailing)
                    .child(
                        h_flex()
                            .w(px(96.))
                            .flex_shrink_0()
                            .justify_end()
                            .items_center()
                            .gap(px(6.))
                            .child(div().size(px(6.)).rounded(px(999.)).bg(status))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(theme::text_muted())
                                    .child(node.status.label()),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    fn node_inline_actions(&self, node: &NodeSummary, cx: &mut Context<Self>) -> AnyElement {
        let online = node.is_online();
        let simulate = !self.is_runtime_open();
        let runtime_open = self.is_runtime_open();
        let can_terminal = online && node.supports_terminal();
        let can_files = online && node.supports_files();
        let can_ssh = online && node.supports_ssh_features();
        let has_pending_host_key = self
            .pending_host_key
            .as_ref()
            .is_some_and(|(machine_id, _)| machine_id.as_str() == node.id.as_str());
        let toggle_icon = if simulate {
            if online {
                IconName::CircleX
            } else {
                IconName::CircleCheck
            }
        } else {
            IconName::Activity
        };
        let edit_node = node.clone();
        let delete_node = node.clone();

        let mut terminal_action = row_action_button(
            "open-terminal",
            IconName::SquareTerminal,
            true,
            can_terminal,
        );
        if can_terminal {
            terminal_action = terminal_action.on_click(cx.listener(|this, _, window, cx| {
                this.model.select_section(AppSection::Terminal);
                this.open_terminal_for_selected(window, cx);
                cx.notify();
                cx.stop_propagation();
            }));
        }
        let mut files_action =
            row_action_button("open-files", IconName::FolderOpen, false, can_files);
        if can_files {
            files_action = files_action.on_click(cx.listener(|this, _, _, cx| {
                this.model.select_section(AppSection::Files);
                this.open_files_for_selected(cx);
                cx.notify();
                cx.stop_propagation();
            }));
        }
        let mut intranet_action =
            row_action_button("open-intranet", IconName::Globe, false, can_ssh);
        if can_ssh {
            intranet_action = intranet_action.on_click(cx.listener(|this, _, window, cx| {
                this.open_intranet(window, cx);
                cx.stop_propagation();
            }));
        }
        let mut key_action = row_action_button(
            "probe-host-key",
            IconName::ShieldCheck,
            false,
            runtime_open && node.supports_ssh_features() && !has_pending_host_key,
        );
        if runtime_open && node.supports_ssh_features() && !has_pending_host_key {
            key_action = key_action.on_click(cx.listener(|this, _, _, cx| {
                this.probe_selected_host_key(cx);
                cx.stop_propagation();
            }));
        }

        h_flex()
            .items_center()
            .gap(px(4.))
            .child(terminal_action.test_support())
            .child(files_action.test_support())
            .child(intranet_action.test_support())
            .child(key_action.test_support())
            .child(
                row_action_button("toggle-status", toggle_icon, false, true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if simulate {
                            if this.model.toggle_selected_status().is_some() {
                                cx.notify();
                            }
                        } else {
                            this.check_selected_node(cx);
                        }
                        cx.stop_propagation();
                    }))
                    .test_support(),
            )
            .child(
                row_action_button("edit-node", IconName::Pencil, false, true)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_edit_node(&edit_node, window, cx);
                        cx.stop_propagation();
                    }))
                    .test_support(),
            )
            .child(
                row_action_button_danger("delete-node", IconName::Trash)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_delete_node(delete_node.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .test_support(),
            )
            .into_any_element()
    }

    fn node_card(
        &self,
        index: usize,
        node: &NodeSummary,
        group_color: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.model.selected_node == Some(index);
        let status = status_color(node.status);
        let user = if node.user.trim().is_empty() {
            "root"
        } else {
            node.user.trim()
        };
        let address = if node.port == 22 {
            node.host.clone()
        } else {
            format!("{}:{}", node.host, node.port)
        };
        let tags = host_tags(node);
        let selected_bg = theme::mix(theme::hex(0x323B49FF), group_color, 0.24);
        let selected_hover_bg = theme::mix(theme::hex(0x3A4556FF), group_color, 0.26);

        v_flex()
            .id(format!("node-{}", node.id))
            .relative()
            .w(px(272.))
            .h(px(118.))
            .flex_shrink_0()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(if selected {
                selected_bg
            } else {
                group_color.opacity(0.08)
            })
            .cursor_pointer()
            .hover(move |style| {
                style.bg(if selected {
                    selected_hover_bg
                } else {
                    group_color.opacity(0.14)
                })
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_node(index, cx);
            }))
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .bottom(px(0.))
                    .w(px(3.))
                    .bg(group_color),
            )
            .child(
                v_flex()
                    .w_full()
                    .pl(px(16.))
                    .pr(px(12.))
                    .py(px(10.))
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(9.))
                            .child(
                                div()
                                    .size(px(30.))
                                    .flex_shrink_0()
                                    .rounded(px(999.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(group_color)
                                    .child(theme::icon(
                                        IconName::Server,
                                        15.,
                                        theme::accent_bright(),
                                    )),
                            )
                            .child(
                                v_flex()
                                    .min_w(px(0.))
                                    .flex_1()
                                    .gap(px(1.))
                                    .child(
                                        h_flex()
                                            .min_w(px(0.))
                                            .items_center()
                                            .gap(px(5.))
                                            .child(
                                                div()
                                                    .min_w(px(0.))
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .text_size(px(13.5))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child(node.name.clone()),
                                            )
                                            .child(protocol_badge(node))
                                            .when(node.is_top, |this| {
                                                this.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .px(px(4.))
                                                        .py(px(1.))
                                                        .rounded(px(4.))
                                                        .bg(theme::accent().opacity(0.14))
                                                        .text_size(px(9.))
                                                        .text_color(theme::accent_bright())
                                                        .child("置顶"),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_muted())
                                            .child(user.to_owned()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(div().size(px(6.)).rounded(px(999.)).bg(status))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_muted())
                                            .child(node.status.label()),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.5))
                                    .text_color(theme::text_body())
                                    .child(address),
                            )
                            .child(div().flex_1()),
                    )
                    .when(selected, |this| {
                        this.child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .child(self.node_inline_actions(node, cx)),
                        )
                    })
                    .when(!selected, |this| {
                        this.child(
                            h_flex()
                                .w_full()
                                .flex_1()
                                .items_center()
                                .gap(px(6.))
                                .children(tags.into_iter().map(|tag| {
                                    div()
                                        .max_w(px(84.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(5.))
                                        .bg(theme::surface().opacity(0.62))
                                        .text_size(px(10.5))
                                        .text_color(theme::text_body())
                                        .child(tag)
                                })),
                        )
                    }),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn host_key_toast(
        &self,
        selected: Option<&NodeSummary>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let node = selected?;
        let mono = cx.theme().mono_font_family.clone();
        let pending = self
            .pending_host_key
            .as_ref()
            .filter(|(machine_id, _)| machine_id.as_str() == node.id.as_str())
            .map(|(_, probe)| probe.clone());
        let error = self.host_key_error.clone();
        if pending.is_none() && error.is_none() {
            return None;
        }

        let content = if let Some(probe) = pending {
            h_flex()
                .px(px(14.))
                .py(px(10.))
                .gap(px(10.))
                .items_center()
                .rounded(px(10.))
                .border_1()
                .border_color(theme::warning().opacity(0.32))
                .bg(theme::surface())
                .child(theme::icon(IconName::ShieldCheck, 15., theme::warning()))
                .child(
                    v_flex()
                        .gap(px(2.))
                        .min_w(px(0.))
                        .child(
                            div()
                                .font_family(mono)
                                .text_size(px(11.5))
                                .text_color(theme::warning())
                                .child(format!("{} · {}", probe.algorithm, probe.fingerprint)),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::text_muted())
                                .child("首次连接前确认主机指纹"),
                        ),
                )
                .child(
                    Button::new("trust-host-key")
                        .primary()
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trust_pending_host_key(cx);
                        }))
                        .label("信任并固定"),
                )
                .child(
                    Button::new("cancel-host-key")
                        .ghost()
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_pending_host_key(cx);
                        }))
                        .label("取消"),
                )
                .into_any_element()
        } else {
            h_flex()
                .px(px(14.))
                .py(px(10.))
                .gap(px(8.))
                .items_center()
                .rounded(px(10.))
                .border_1()
                .border_color(theme::danger().opacity(0.28))
                .bg(theme::surface())
                .child(theme::icon(IconName::CircleAlert, 14., theme::danger()))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::danger())
                        .child(error.unwrap_or_default()),
                )
                .into_any_element()
        };

        Some(
            div()
                .absolute()
                .left(px(0.))
                .right(px(0.))
                .bottom(px(14.))
                .flex()
                .justify_center()
                .child(div().max_w(px(560.)).child(content))
                .into_any_element(),
        )
    }
}

fn protocol_badge(node: &NodeSummary) -> AnyElement {
    let tone = match node.protocol {
        MachineProtocol::Ssh => theme::accent(),
        MachineProtocol::Ftp => theme::warning(),
        MachineProtocol::Ftps => theme::success(),
        MachineProtocol::Telnet => theme::danger(),
    };
    div()
        .id(format!("node-protocol-badge-{}", node.id))
        .flex_shrink_0()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(tone.opacity(0.14))
        .text_size(px(9.5))
        .font_medium()
        .text_color(tone)
        .child(node.protocol.label())
        .test_support()
        .into_any_element()
}

fn protocol_gate_banner(node: &NodeSummary) -> AnyElement {
    let capabilities = match node.protocol {
        MachineProtocol::Ssh => "终端、文件、系统中心、浏览器与远程桌面",
        MachineProtocol::Ftp | MachineProtocol::Ftps => {
            "仅文件工作台；浏览器、远程桌面与系统中心已禁用"
        }
        MachineProtocol::Telnet => "仅 Telnet 终端；文件、浏览器、远程桌面与系统中心已禁用",
    };
    div()
        .id("protocol-gate-hint")
        .w_full()
        .child(notice_banner(
            if node.protocol == MachineProtocol::Telnet {
                theme::warning()
            } else {
                theme::accent()
            },
            IconName::Info,
            format!(
                "{} 协议能力：{capabilities}。{}",
                node.protocol.label(),
                if node.is_online() {
                    "当前节点在线。"
                } else {
                    "当前节点离线，所有远程入口仍保持禁用。"
                }
            ),
        ))
        .test_support()
        .into_any_element()
}

pub(super) fn node_group_label(node: &NodeSummary) -> String {
    if node.group.trim().is_empty() {
        "未分组".to_owned()
    } else {
        node.group.trim().to_owned()
    }
}

pub(super) fn group_names(nodes: &[NodeSummary]) -> Vec<String> {
    let mut names = Vec::new();
    for node in nodes {
        let label = node_group_label(node);
        if !names.contains(&label) {
            names.push(label);
        }
    }
    names
}

pub(super) fn node_matches_query(node: &NodeSummary, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    [
        node.name.as_str(),
        node.host.as_str(),
        node.user.as_str(),
        node.group.as_str(),
        node.region.as_str(),
        node.os.as_str(),
        node.remark.as_str(),
        node.proxy_jump.as_str(),
        node.id.as_str(),
        node.protocol.as_str(),
        node.protocol.label(),
        match node.protocol {
            MachineProtocol::Ssh => "sftp ssh",
            MachineProtocol::Ftp => "ftp",
            MachineProtocol::Ftps => "ftps ftp tls",
            MachineProtocol::Telnet => "telnet",
        },
    ]
    .iter()
    .any(|field| field.to_lowercase().contains(&query))
        || node
            .tags
            .iter()
            .any(|tag| tag.to_lowercase().contains(&query))
}

fn host_tags(node: &NodeSummary) -> Vec<String> {
    let mut tags = node.tags.clone();
    let os = node.os.trim();
    let os = os.strip_prefix("Linux · ").unwrap_or(os);
    if tags.len() < 2 && !os.is_empty() && os != "SSH 节点" {
        tags.push(os.replace(" · ", " "));
    }
    if let Some(region) = node
        .region
        .split('·')
        .map(str::trim)
        .rfind(|part| !part.is_empty() && !part.starts_with("分组"))
        && tags.len() < 2
        && !tags.iter().any(|tag| tag == region)
    {
        tags.push(region.to_owned());
    }
    tags.truncate(2);
    tags
}

fn row_action_button(
    id: &'static str,
    icon: IconName,
    primary: bool,
    enabled: bool,
) -> Stateful<Div> {
    let foreground = if !enabled {
        theme::text_faint().opacity(0.6)
    } else if primary {
        theme::primary_ink()
    } else {
        theme::text_muted()
    };
    let base = div()
        .id(id)
        .size(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .when(primary || !enabled, |this| {
            this.border_1()
                .border_color(if !enabled {
                    theme::hairline_soft()
                } else {
                    theme::primary_hover()
                })
                .bg(if !enabled {
                    theme::surface().opacity(0.35)
                } else {
                    theme::primary()
                })
        })
        .child(theme::icon(icon, 15., foreground));
    if enabled && primary {
        base.cursor_pointer()
            .hover(|style| style.bg(theme::primary_hover()))
    } else if enabled {
        base.cursor_pointer()
            .hover(|style| style.bg(theme::surface_raised()))
    } else {
        base
    }
}

fn view_toggle_button(id: &'static str, icon: IconName, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .when(active, |this| this.bg(theme::surface_hover()))
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_raised()))
        .child(theme::icon(
            icon,
            14.,
            if active {
                theme::text_strong()
            } else {
                theme::text_muted()
            },
        ))
}

fn row_action_button_danger(id: &'static str, icon: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|style| style.bg(theme::danger().opacity(0.18)))
        .child(theme::icon(icon, 15., theme::text_muted()))
}

pub(super) fn validate_intranet_url(value: &str) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("请输入服务器内网地址".to_owned());
    }
    if value.len() > 2048 {
        return Err("服务器内网地址过长（最多 2048 个字符）".to_owned());
    }
    if value
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("服务器内网地址不能包含空白或控制字符".to_owned());
    }
    if let Some((scheme, rest)) = value.split_once("://") {
        if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
            return Err("只支持 http 或 https 地址".to_owned());
        }
        if rest.trim_matches('/').is_empty() {
            return Err("地址中缺少主机名".to_owned());
        }
    } else if let Some((prefix, suffix)) = value.split_once(':')
        && !prefix.contains(['/', ':', '[', ']'])
        && !suffix.starts_with(|character: char| character.is_ascii_digit())
    {
        return Err("只支持 http、https 或主机名[:端口]格式".to_owned());
    }
    if value.starts_with('-') {
        return Err("地址不能以 '-' 开头".to_owned());
    }
    Ok(())
}

fn host_catalog_format_for_path(path: &std::path::Path, content: &str) -> HostCatalogExportFormat {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "json" => HostCatalogExportFormat::Json,
        "csv" => HostCatalogExportFormat::Csv,
        "ssh" | "conf" | "config" => HostCatalogExportFormat::OpenSsh,
        _ => {
            let trimmed = content.trim_start();
            if trimmed.starts_with('{') {
                HostCatalogExportFormat::Json
            } else if trimmed
                .lines()
                .any(|line| line.trim_start().starts_with("Host "))
                || content.trim().is_empty()
            {
                HostCatalogExportFormat::OpenSsh
            } else {
                HostCatalogExportFormat::Csv
            }
        }
    }
}

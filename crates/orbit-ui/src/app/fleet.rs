//! 机群总览：主机列表、筛选、详情面板与服务器内网入口。

use super::*;

impl OrbitShell {
    pub(super) fn open_intranet(&mut self, cx: &mut Context<Self>) {
        let action = self.model.prepare_intranet_open();
        let BrowserAction::Ready { node_id, endpoint } = action else {
            cx.notify();
            return;
        };
        let runtime = match &self.binding {
            RuntimeBinding::Open { runtime } => runtime.clone(),
            RuntimeBinding::Demo
            | RuntimeBinding::Locked { .. }
            | RuntimeBinding::Failed { .. } => {
                cx.notify();
                return;
            }
        };
        self.model.activity = format!("正在经 {endpoint} 建立 SSH SOCKS 与本机浏览器…");
        cx.notify();

        let task = cx
            .background_executor()
            .spawn(async move { runtime.open_browser_blocking(&node_id, "") });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(opened) => {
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
                        this.model.activity =
                            format!("无法打开服务器内网 ({}): {error}", error.code());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn probe_selected_host_key(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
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

    pub(super) fn check_selected_node(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let node_id = node.id.clone();
        let task_id = node_id.clone();
        self.model.activity = format!("正在通过 SSH 检测 {}…", node.endpoint());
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
        let selected_online = selected.as_ref().is_some_and(NodeSummary::is_online);
        let query = self.search_query(cx);
        let group_names = group_names(&self.model.nodes);
        let groups = self.visible_groups(&group_names, &query);
        let online = self.model.online_count();
        let attention = self.model.offline_count();
        let stats = match self.model.average_latency_ms() {
            Some(value) => format!("{online} 在线 · {attention} 需关注 · 平均 {value} ms"),
            None => format!("{online} 在线 · {attention} 需关注"),
        };

        v_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(theme::canvas())
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px(px(20.))
                    .pt(px(14.))
                    .pb(px(14.))
                    .gap(px(10.))
                    .child(self.hosts_toolbar(selected_online, cx))
                    .child(self.hosts_filter_bar(&group_names, &stats, cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_stretch()
                            .gap(px(14.))
                            .child(self.hosts_list(&groups, cx))
                            .child(self.detail_panel(selected, selected_online, cx)),
                    ),
            )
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
            let nodes = self
                .model
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, node)| {
                    node_group_label(node) == *name && node_matches_query(node, query)
                })
                .collect::<Vec<_>>();
            if !nodes.is_empty() {
                groups.push((order, name.clone(), nodes));
            }
        }
        groups
    }

    pub(super) fn hosts_toolbar(
        &self,
        selected_online: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .flex_shrink_0()
            .h(px(36.))
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w(px(180.)).max_w(px(460.)).when_some(
                self.search_input.as_ref(),
                |this, input| {
                    this.child(
                        h_flex()
                            .h(px(34.))
                            .w_full()
                            .items_center()
                            .gap(px(7.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme::hairline())
                            .bg(theme::surface_raised())
                            .child(theme::icon(IconName::Search, 13., theme::text_faint()))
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
                    .h(px(34.))
                    .px(px(14.))
                    .rounded(px(8.))
                    .disabled(!selected_online)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.model.select_section(AppSection::Terminal);
                        this.open_terminal_for_selected(window, cx);
                        cx.notify();
                    }))
                    .label("连接"),
            )
            .child(div().flex_1())
            .child(
                Button::new("new-node")
                    .primary()
                    .h(px(34.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_create_node(window, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::Plus, 13., theme::primary_ink()))
                            .child(
                                div()
                                    .text_size(px(12.))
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
            .gap(px(10.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.))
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
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme::text_faint())
                    .child(stats.to_owned()),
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
        let dot_color = order.map(theme::group_color);
        div()
            .id(match order {
                None => "filter-all".to_owned(),
                Some(order) => format!("filter-group-{order}"),
            })
            .h(px(26.))
            .px(px(9.))
            .flex()
            .items_center()
            .gap(px(5.))
            .rounded(px(6.))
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
            .when_some(dot_color, |this, color| {
                this.child(div().size(px(6.)).rounded(px(999.)).bg(color))
            })
            .child(
                div()
                    .text_size(px(11.))
                    .font_medium()
                    .text_color(if active {
                        theme::text_strong()
                    } else {
                        theme::text_muted()
                    })
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .text_size(px(10.))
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
        let mono = cx.theme().mono_font_family.clone();
        let empty = groups.iter().all(|(_, _, nodes)| nodes.is_empty());
        v_flex()
            .id("node-list")
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .gap(px(12.))
            .overflow_y_scroll()
            .when(empty, |this| this.child(self.empty_nodes()))
            .children(groups.iter().map(|(order, name, nodes)| {
                let color = theme::group_color(*order);
                v_flex()
                    .flex_shrink_0()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .h(px(26.))
                            .px(px(4.))
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::ChevronDown, 12., theme::text_faint()))
                            .child(div().size(px(6.)).rounded(px(999.)).bg(color))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_semibold()
                                    .text_color(theme::text_muted())
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme::text_faint())
                                    .child(nodes.len().to_string()),
                            ),
                    )
                    .children(
                        nodes
                            .iter()
                            .map(|(index, node)| self.node_row(*index, node, &mono, color, cx)),
                    )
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
            .py(px(48.))
            .child(
                div()
                    .size(px(42.))
                    .rounded(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme::surface_raised())
                    .border_1()
                    .border_color(theme::hairline())
                    .child(theme::icon(IconName::Server, 18., theme::text_faint())),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_medium()
                    .text_color(theme::text_body())
                    .child(if self.model.nodes.is_empty() {
                        "还没有节点"
                    } else {
                        "没有匹配的节点"
                    }),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child(if self.model.nodes.is_empty() {
                        "通过“新建节点”接入第一台服务器"
                    } else {
                        "切换筛选条件查看其他节点"
                    }),
            )
            .into_any_element()
    }

    pub(super) fn node_row(
        &self,
        index: usize,
        node: &NodeSummary,
        mono: &SharedString,
        group_color: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.model.selected_node == Some(index);
        let status = status_color(node.status);
        let latency = node
            .latency_ms
            .map_or_else(|| "—".to_owned(), |value| format!("{value} ms"));
        let endpoint = node.endpoint();
        let region = node.region.trim();
        let tags = if region.is_empty() || region.starts_with("分组 · ") || region == "未分组"
        {
            node.os.trim().to_owned()
        } else {
            format!("{} · {region}", node.os.trim())
        };

        div()
            .id(format!("node-{}", node.id))
            .w_full()
            .h(px(48.))
            .flex_shrink_0()
            .pl(px(8.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(if selected {
                group_color.opacity(0.45)
            } else {
                theme::transparent()
            })
            .bg(if selected {
                group_color.opacity(0.16)
            } else {
                group_color.opacity(0.075)
            })
            .cursor_pointer()
            .hover(|style| {
                style.bg(if selected {
                    group_color.opacity(0.2)
                } else {
                    group_color.opacity(0.13)
                })
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_node(index, cx);
            }))
            .child(
                div()
                    .w(px(2.5))
                    .h(px(22.))
                    .flex_shrink_0()
                    .rounded(px(999.))
                    .bg(group_color),
            )
            .child(
                div()
                    .size(px(28.))
                    .flex_shrink_0()
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(group_color.opacity(0.16))
                    .child(theme::icon(IconName::Server, 14., group_color)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        div()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.5))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child(node.name.clone()),
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(mono.clone())
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child(endpoint),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(148.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(10.))
                    .text_color(theme::text_faint())
                    .child(tags),
            )
            .child(
                div()
                    .w(px(56.))
                    .flex_shrink_0()
                    .text_right()
                    .font_family(mono.clone())
                    .text_size(px(10.5))
                    .text_color(if node.is_online() {
                        theme::text_muted()
                    } else {
                        theme::text_faint()
                    })
                    .child(latency),
            )
            .child(
                h_flex()
                    .w(px(56.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(5.))
                    .child(div().size(px(6.)).rounded(px(999.)).bg(status))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(if node.is_online() {
                                theme::text_muted()
                            } else {
                                status
                            })
                            .child(node.status.label()),
                    ),
            )
            .child(theme::icon(
                IconName::ChevronRight,
                13.,
                if selected {
                    theme::text_muted()
                } else {
                    theme::text_faint().opacity(0.6)
                },
            ))
            .test_support()
            .into_any_element()
    }

    pub(super) fn detail_panel(
        &self,
        selected: Option<NodeSummary>,
        _selected_online: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = match selected.as_ref() {
            Some(node) => self.node_detail(node, cx),
            None => self.no_selection_detail(),
        };
        v_flex()
            .w(px(336.))
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .child(content)
            .into_any_element()
    }

    pub(super) fn no_selection_detail(&self) -> AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(9.))
            .p(px(24.))
            .child(
                div()
                    .size(px(44.))
                    .rounded(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme::surface_raised())
                    .border_1()
                    .border_color(theme::hairline())
                    .child(theme::icon(IconName::Server, 18., theme::text_faint())),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_medium()
                    .text_color(theme::text_body())
                    .child("未选择节点"),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::text_faint())
                    .child("从左侧列表选择一个节点，查看连接状态与远程入口。"),
            )
            .into_any_element()
    }

    pub(super) fn node_actions(&self, node: &NodeSummary, cx: &mut Context<Self>) -> AnyElement {
        let edit_node = node.clone();
        let delete_node = node.clone();
        h_flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .id("edit-node")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::surface_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_edit_node(&edit_node, window, cx);
                    }))
                    .child(theme::icon(IconName::Pencil, 13., theme::text_muted()))
                    .test_support(),
            )
            .child(
                div()
                    .id("delete-node")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::danger().opacity(0.14)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_delete_node(delete_node.clone(), cx);
                    }))
                    .child(theme::icon(IconName::Trash, 13., theme::text_muted()))
                    .test_support(),
            )
            .into_any_element()
    }

    pub(super) fn node_detail(&self, node: &NodeSummary, cx: &mut Context<Self>) -> AnyElement {
        let online = node.is_online();
        let simulate = !self.is_runtime_open();
        let runtime_open = self.is_runtime_open();
        let mono = cx.theme().mono_font_family.clone();
        let endpoint = node.endpoint();
        let copy_endpoint = endpoint.clone();
        let pending_host_key = self
            .pending_host_key
            .as_ref()
            .filter(|(machine_id, _)| machine_id.as_str() == node.id.as_str())
            .map(|(_, probe)| probe.clone());
        let has_pending_host_key = pending_host_key.is_some();
        let browser_detail = match self.model.last_browser_action.as_ref() {
            Some(BrowserAction::Ready { endpoint, .. }) => format!("已准备 · {endpoint}"),
            Some(BrowserAction::BlockedOffline { .. }) => "节点离线，远程入口已锁定".to_owned(),
            Some(BrowserAction::NoNode) => "请先选择节点".to_owned(),
            None => "经 SSH SOCKS 调用本机浏览器".to_owned(),
        };

        let terminal_tile = detail_action(
            "open-terminal",
            IconName::SquareTerminal,
            "打开终端",
            online,
        );
        let terminal_tile = if online {
            terminal_tile.on_click(cx.listener(|this, _, window, cx| {
                this.model.select_section(AppSection::Terminal);
                this.open_terminal_for_selected(window, cx);
                cx.notify();
            }))
        } else {
            terminal_tile
        };
        let terminal_tile = terminal_tile.test_support();

        let toggle_label = if simulate {
            if online {
                "标记离线"
            } else {
                "恢复在线"
            }
        } else {
            "检测连接"
        };
        let toggle_icon = if simulate {
            if online {
                IconName::CircleX
            } else {
                IconName::CircleCheck
            }
        } else {
            IconName::Activity
        };
        let toggle_tile = detail_action("toggle-status", toggle_icon, toggle_label, true)
            .on_click(cx.listener(move |this, _, _, cx| {
                if simulate {
                    if this.model.toggle_selected_status().is_some() {
                        cx.notify();
                    }
                } else {
                    this.check_selected_node(cx);
                }
            }))
            .test_support();

        let probe_label = if runtime_open {
            "探测 SSH 主机密钥"
        } else {
            "连接工作区后可探测主机密钥"
        };

        let trust_section = v_flex()
            .p(px(12.))
            .gap(px(3.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(7.))
                    .child(theme::icon(IconName::ShieldCheck, 14., theme::text_muted()))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_semibold()
                            .text_color(theme::text_faint())
                            .child("主机信任"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(theme::text_faint())
                            .child("首次连接前确认指纹"),
                    ),
            )
            .when_some(pending_host_key, |this, probe| {
                let fingerprint = format!("{} · {}", probe.algorithm, probe.fingerprint);
                this.child(
                    v_flex()
                        .gap(px(8.))
                        .p(px(10.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(theme::warning().opacity(0.30))
                        .bg(theme::warning().opacity(0.07))
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(9.5))
                                .text_color(theme::warning())
                                .child(fingerprint),
                        )
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .child(
                                    Button::new("trust-host-key")
                                        .primary()
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(7.))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.trust_pending_host_key(cx);
                                        }))
                                        .label("信任并固定"),
                                )
                                .child(
                                    Button::new("cancel-host-key")
                                        .ghost()
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(7.))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_pending_host_key(cx);
                                        }))
                                        .label("取消"),
                                ),
                        ),
                )
            })
            .when(!has_pending_host_key, |this| {
                this.child(
                    Button::new("probe-host-key")
                        .outline()
                        .w_full()
                        .h(px(30.))
                        .rounded(px(8.))
                        .disabled(!runtime_open)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.probe_selected_host_key(cx);
                        }))
                        .label(probe_label),
                )
            })
            .when_some(self.host_key_error.clone(), |this, error| {
                this.child(
                    div()
                        .w_full()
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(theme::danger().opacity(0.10))
                        .border_1()
                        .border_color(theme::danger().opacity(0.25))
                        .text_size(px(10.))
                        .text_color(theme::danger())
                        .child(error),
                )
            });

        v_flex()
            .id("node-detail")
            .h_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .p(px(12.))
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_semibold()
                                    .text_color(theme::text_faint())
                                    .child("当前节点"),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(self.node_actions(node, cx))
                                    .child(status_badge(node.status)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_semibold()
                            .text_color(theme::text_strong())
                            .child(node.name.clone()),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(theme::text_muted())
                                    .child(endpoint.clone()),
                            )
                            .child(
                                div()
                                    .id("copy-endpoint")
                                    .size(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_hover()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_endpoint.clone(),
                                        ));
                                        this.model.activity =
                                            format!("已复制节点地址 {copy_endpoint}");
                                        cx.notify();
                                    }))
                                    .child(theme::icon(IconName::Copy, 12., theme::text_faint())),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(meta_chip(node.os.clone()))
                            .child(meta_chip(node.region.clone())),
                    )
                    .when(
                        !node.proxy_jump.is_empty() || !node.remark.is_empty(),
                        |this| {
                            let mut detail = String::new();
                            if !node.proxy_jump.is_empty() {
                                detail.push_str("经跳板 ");
                                detail.push_str(&node.proxy_jump);
                            }
                            if !node.remark.is_empty() {
                                if !detail.is_empty() {
                                    detail.push_str(" · ");
                                }
                                detail.push_str(&node.remark);
                            }
                            this.child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(theme::icon(IconName::Route, 12., theme::text_faint()))
                                    .child(
                                        div()
                                            .min_w(px(0.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(10.))
                                            .text_color(theme::text_faint())
                                            .child(detail),
                                    ),
                            )
                        },
                    ),
            )
            .child(hairline())
            .child(
                v_flex()
                    .p(px(12.))
                    .gap(px(4.))
                    .child(self.intranet_cta(online, &browser_detail, cx))
                    .child(h_flex().gap(px(6.)).child(terminal_tile).child(toggle_tile)),
            )
            .child(hairline())
            .child(connection_chain(node))
            .child(hairline())
            .child(trust_section)
            .into_any_element()
    }

    pub(super) fn intranet_cta(
        &self,
        enabled: bool,
        subtitle: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = div()
            .id("open-intranet")
            .w_full()
            .h(px(42.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(11.));
        let base = if enabled {
            base.bg(theme::primary())
                .border_1()
                .border_color(theme::primary_hover())
                .cursor_pointer()
                .hover(|style| style.bg(theme::primary_hover()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_intranet(cx);
                }))
        } else {
            base.bg(theme::surface_raised())
                .border_1()
                .border_color(theme::hairline())
        };
        let foreground = if enabled {
            theme::primary_ink()
        } else {
            theme::text_faint()
        };
        base.child(theme::icon(IconName::Globe, 17., foreground))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_semibold()
                            .text_color(if enabled {
                                theme::primary_ink()
                            } else {
                                theme::text_muted()
                            })
                            .child("打开服务器内网"),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(if enabled {
                                theme::primary_ink().opacity(0.62)
                            } else {
                                theme::text_faint()
                            })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(if enabled {
                                subtitle.to_owned()
                            } else {
                                "终端、文件、系统中心与内网入口均已锁定".to_owned()
                            }),
                    ),
            )
            .child(theme::icon(IconName::ArrowUpRight, 14., foreground))
            .test_support()
            .into_any_element()
    }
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
        node.id.as_str(),
    ]
    .iter()
    .any(|field| field.to_lowercase().contains(&query))
}

pub(super) fn chain_rail() -> AnyElement {
    div()
        .ml(px(10.))
        .h(px(5.))
        .w(px(1.))
        .bg(theme::hairline_strong())
        .into_any_element()
}

pub(super) fn chain_row(
    icon: IconName,
    title: String,
    detail: String,
    color: Hsla,
    lit: bool,
) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(9.))
        .child(
            div()
                .size(px(22.))
                .flex_shrink_0()
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .bg(color.opacity(if lit { 0.12 } else { 0.05 }))
                .border_1()
                .border_color(color.opacity(if lit { 0.22 } else { 0.08 }))
                .child(theme::icon(icon, 12., color)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_medium()
                        .text_color(if lit {
                            theme::text_body()
                        } else {
                            theme::text_muted()
                        })
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(theme::text_faint())
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(detail),
                ),
        )
        .into_any_element()
}

pub(super) fn connection_chain(node: &NodeSummary) -> AnyElement {
    let online = node.is_online();
    let tunnel_color = if online {
        theme::accent()
    } else {
        theme::text_faint()
    };
    let target_color = if online {
        theme::success()
    } else {
        theme::text_faint()
    };
    v_flex()
        .p(px(12.))
        .gap(px(3.))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(10.))
                        .font_semibold()
                        .text_color(theme::text_faint())
                        .child("连接链路"),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(5.))
                        .bg(theme::surface_raised())
                        .text_size(px(9.))
                        .text_color(theme::text_muted())
                        .child("SSH · SOCKS5"),
                ),
        )
        .child(chain_row(
            IconName::Globe,
            "本机浏览器".to_owned(),
            "独立隔离 Profile · 不污染日常浏览器".to_owned(),
            theme::accent(),
            true,
        ))
        .child(chain_rail())
        .child(chain_row(
            IconName::Server,
            format!("SSH 隧道 · {}", node.name),
            format!("{}@{}:{}", node.user, node.host, node.port),
            tunnel_color,
            online,
        ))
        .child(chain_rail())
        .child(chain_row(
            IconName::Wifi,
            "服务器内网".to_owned(),
            "仅该节点可达的内网地址".to_owned(),
            target_color,
            online,
        ))
        .into_any_element()
}

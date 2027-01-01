//! 主机视图：分组主机列表、顶部搜索与选中主机操作条。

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
                    .pt(px(18.))
                    .pb(px(16.))
                    .gap(px(12.))
                    .child(self.hosts_toolbar(selected_online, cx))
                    .child(self.hosts_filter_bar(&group_names, &stats, cx))
                    .child(self.hosts_list(&groups, cx))
                    .when_some(selected, |this, node| {
                        this.child(self.selection_bar(node, cx))
                    }),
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
            .h(px(38.))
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
                                    .h(px(38.))
                                    .w_full()
                                    .items_center()
                                    .gap(px(8.))
                                    .px(px(12.))
                                    .rounded(px(10.))
                                    .border_1()
                                    .border_color(theme::hairline())
                                    .bg(theme::surface())
                                    .child(theme::icon(IconName::Search, 15., theme::text_faint()))
                                    .child(
                                        Input::new(input)
                                            .id("node-search")
                                            .bordered(false)
                                            .appearance(false)
                                            .h(px(28.))
                                            .w_full(),
                                    ),
                            )
                        },
                    ))
                    .child(
                        Button::new("quick-connect")
                            .secondary()
                            .h(px(38.))
                            .px(px(16.))
                            .rounded(px(10.))
                            .disabled(!selected_online)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.model.select_section(AppSection::Terminal);
                                this.open_terminal_for_selected(window, cx);
                                cx.notify();
                            }))
                            .label("连接"),
                    ),
            )
            .child(
                Button::new("import-backup")
                    .secondary()
                    .h(px(38.))
                    .px(px(14.))
                    .rounded(px(10.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_backup_restore(window, cx);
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
                    .h(px(38.))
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
                div()
                    .flex_shrink_0()
                    .text_size(px(11.5))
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
        div()
            .id(match order {
                None => "filter-all".to_owned(),
                Some(order) => format!("filter-group-{order}"),
            })
            .h(px(28.))
            .px(px(11.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .bg(if active {
                theme::surface_raised()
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
                    .text_size(px(12.))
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
                    .text_size(px(11.))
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
                v_flex()
                    .flex_shrink_0()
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
                    .children(
                        nodes
                            .iter()
                            .map(|(index, node)| self.node_row(*index, node, color, cx)),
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

        div()
            .id(format!("node-{}", node.id))
            .relative()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(if selected {
                group_color.opacity(0.36)
            } else {
                group_color.opacity(0.11)
            })
            .cursor_pointer()
            .hover(move |style| {
                style.bg(if selected {
                    group_color.opacity(0.40)
                } else {
                    group_color.opacity(0.18)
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
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.5))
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
                            .text_size(px(13.5))
                            .text_color(theme::text_body())
                            .child(address),
                    )
                    .child(
                        h_flex()
                            .w(px(210.))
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
                                    .bg(theme::surface().opacity(0.82))
                                    .text_size(px(11.))
                                    .text_color(theme::text_body())
                                    .child(tag)
                            })),
                    )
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
                                    .text_size(px(12.5))
                                    .text_color(theme::text_muted())
                                    .child(node.status.label()),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn selection_bar(&self, node: NodeSummary, cx: &mut Context<Self>) -> AnyElement {
        let online = node.is_online();
        let simulate = !self.is_runtime_open();
        let runtime_open = self.is_runtime_open();
        let mono = cx.theme().mono_font_family.clone();
        let endpoint = node.endpoint();
        let edit_node = node.clone();
        let delete_node = node.clone();
        let pending_host_key = self
            .pending_host_key
            .as_ref()
            .filter(|(machine_id, _)| machine_id.as_str() == node.id.as_str())
            .map(|(_, probe)| probe.clone());
        let has_pending_host_key = pending_host_key.is_some();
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

        v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(8.))
            .when_some(pending_host_key, |this, probe| {
                let fingerprint = format!("{} · {}", probe.algorithm, probe.fingerprint);
                this.child(
                    h_flex()
                        .w_full()
                        .px(px(16.))
                        .py(px(10.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(theme::warning().opacity(0.32))
                        .bg(theme::warning().opacity(0.08))
                        .child(theme::icon(IconName::ShieldCheck, 15., theme::warning()))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(2.))
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(11.5))
                                        .text_color(theme::warning())
                                        .child(fingerprint),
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
                        ),
                )
            })
            .when_some(self.host_key_error.clone(), |this, error| {
                this.child(
                    div()
                        .w_full()
                        .px(px(14.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .bg(theme::danger().opacity(0.10))
                        .border_1()
                        .border_color(theme::danger().opacity(0.25))
                        .text_size(px(11.5))
                        .text_color(theme::danger())
                        .child(error),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .h(px(58.))
                    .px(px(16.))
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::hairline())
                    .bg(theme::surface())
                    .child(
                        div()
                            .size(px(7.))
                            .rounded(px(999.))
                            .bg(status_color(node.status)),
                    )
                    .child(
                        v_flex()
                            .min_w(px(120.))
                            .flex_1()
                            .gap(px(1.))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(13.))
                                    .font_semibold()
                                    .text_color(theme::text_strong())
                                    .child(node.name.clone()),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(mono.clone())
                                    .text_size(px(11.))
                                    .text_color(theme::text_muted())
                                    .child(endpoint),
                            ),
                    )
                    .child(
                        fleet_button(
                            "open-terminal",
                            IconName::SquareTerminal,
                            "打开终端",
                            true,
                            online,
                        )
                        .when(online, |this| {
                            this.on_click(cx.listener(|this, _, window, cx| {
                                this.model.select_section(AppSection::Terminal);
                                this.open_terminal_for_selected(window, cx);
                                cx.notify();
                            }))
                        })
                        .test_support(),
                    )
                    .child(
                        fleet_button(
                            "open-intranet",
                            IconName::Globe,
                            "服务器内网",
                            false,
                            online,
                        )
                        .when(online, |this| {
                            this.on_click(cx.listener(|this, _, _, cx| {
                                this.open_intranet(cx);
                            }))
                        })
                        .test_support(),
                    )
                    .when(!has_pending_host_key, |this| {
                        this.child(
                            fleet_button(
                                "probe-host-key",
                                IconName::ShieldCheck,
                                "主机密钥",
                                false,
                                runtime_open,
                            )
                            .when(runtime_open, |this| {
                                this.on_click(cx.listener(|this, _, _, cx| {
                                    this.probe_selected_host_key(cx);
                                }))
                            })
                            .test_support(),
                        )
                    })
                    .child(
                        fleet_button("toggle-status", toggle_icon, toggle_label, false, true)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if simulate {
                                    if this.model.toggle_selected_status().is_some() {
                                        cx.notify();
                                    }
                                } else {
                                    this.check_selected_node(cx);
                                }
                            }))
                            .test_support(),
                    )
                    .child(
                        fleet_icon_button("edit-node", IconName::Pencil, false)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_edit_node(&edit_node, window, cx);
                            }))
                            .test_support(),
                    )
                    .child(
                        fleet_icon_button("delete-node", IconName::Trash, true)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_node(delete_node.clone(), cx);
                            }))
                            .test_support(),
                    ),
            )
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

fn host_tags(node: &NodeSummary) -> Vec<String> {
    let mut tags = Vec::new();
    let os = node.os.trim();
    let os = os.strip_prefix("Linux · ").unwrap_or(os);
    if !os.is_empty() && os != "SSH 节点" {
        tags.push(os.replace(" · ", " "));
    }
    if let Some(region) = node
        .region
        .split('·')
        .map(str::trim)
        .rfind(|part| !part.is_empty() && !part.starts_with("分组"))
        && !tags.iter().any(|tag| tag == region)
    {
        tags.push(region.to_owned());
    }
    tags.truncate(2);
    tags
}

fn fleet_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    primary: bool,
    enabled: bool,
) -> Stateful<Div> {
    let foreground = if !enabled {
        theme::text_faint()
    } else if primary {
        theme::primary_ink()
    } else {
        theme::text_body()
    };
    let base = div()
        .id(id)
        .h(px(32.))
        .px(px(11.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(if !enabled {
            theme::hairline_soft()
        } else if primary {
            theme::primary_hover()
        } else {
            theme::hairline()
        })
        .bg(if !enabled {
            theme::surface_inset()
        } else if primary {
            theme::primary()
        } else {
            theme::surface_raised()
        })
        .child(theme::icon(icon, 14., foreground))
        .child(
            div()
                .text_size(px(12.))
                .font_medium()
                .text_color(foreground)
                .child(label),
        );
    if enabled && primary {
        base.cursor_pointer()
            .hover(|style| style.bg(theme::primary_hover()))
    } else if enabled {
        base.cursor_pointer()
            .hover(|style| style.bg(theme::surface_hover()))
    } else {
        base
    }
}

fn fleet_icon_button(id: &'static str, icon: IconName, danger: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface_raised())
        .cursor_pointer()
        .hover(move |style| {
            style.bg(if danger {
                theme::danger().opacity(0.16)
            } else {
                theme::surface_hover()
            })
        })
        .child(theme::icon(icon, 14., theme::text_body()))
}

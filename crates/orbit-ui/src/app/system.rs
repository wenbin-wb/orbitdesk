//! 系统中心：SSH 只读盘点仪表盘与预览。

use super::*;

impl OrbitShell {
    pub(super) fn open_system_for_selected(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
        if !node.is_online() {
            self.model.activity = format!("{} 当前离线，无法读取系统信息", node.name);
            cx.notify();
            return;
        }
        if !self.is_runtime_open() {
            return;
        }
        if let Some(state) = &self.system_state
            && state.node_id == node.id
            && (state.loading || state.inventory.is_some())
        {
            return;
        }
        self.system_state = Some(SystemState {
            node_id: node.id.clone(),
            node_name: node.name.clone(),
            loading: true,
            error: None,
            inventory: None,
        });
        self.model.activity = format!("正在读取 {} 的系统信息…", node.name);
        self.load_system_inventory(node.id, cx);
        cx.notify();
    }

    pub(super) fn load_system_inventory(&mut self, node_id: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        if let Some(state) = self.system_state.as_mut() {
            if state.node_id != node_id {
                return;
            }
            state.loading = true;
            state.error = None;
        }
        let task_node_id = node_id.clone();
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.system_inventory_blocking(&task_node_id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(state) = this.system_state.as_mut() else {
                    return;
                };
                if state.node_id != node_id {
                    return;
                }
                state.loading = false;
                match result {
                    Ok(inventory) => {
                        let summary = if inventory.hostname.is_empty() {
                            state.node_name.clone()
                        } else {
                            inventory.hostname.clone()
                        };
                        let message = format!("已读取 {summary} 的系统概览");
                        state.inventory = Some(inventory);
                        state.error = None;
                        this.model.activity = message;
                    }
                    Err(error) => {
                        let message = format!("系统盘点失败 ({}): {error}", error.code());
                        state.error = Some(message.clone());
                        this.model.activity = message;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_system(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.system_state.as_ref() else {
            return;
        };
        let node_id = state.node_id.clone();
        self.load_system_inventory(node_id, cx);
    }

    pub(super) fn start_system_auto_refresh(&mut self, cx: &mut Context<Self>) {
        self.system_refresh_generation = self.system_refresh_generation.wrapping_add(1);
        let generation = self.system_refresh_generation;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let keep_going = this.update(cx, |this, cx| {
                    if this.system_refresh_generation != generation || !this.system_auto_refresh {
                        return false;
                    }
                    if this.model.active_section == AppSection::System
                        && this.is_runtime_open()
                        && this
                            .system_state
                            .as_ref()
                            .is_some_and(|state| !state.loading && state.inventory.is_some())
                    {
                        this.refresh_system(cx);
                    }
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn toggle_system_auto_refresh(&mut self, cx: &mut Context<Self>) {
        self.system_auto_refresh = !self.system_auto_refresh;
        if self.system_auto_refresh {
            self.start_system_auto_refresh(cx);
        } else {
            self.system_refresh_generation = self.system_refresh_generation.wrapping_add(1);
        }
        self.persist_system_auto_refresh();
        self.model.activity = if self.system_auto_refresh {
            "已开启系统监控自动刷新（每 5 秒）".to_owned()
        } else {
            "已关闭系统监控自动刷新".to_owned()
        };
        cx.notify();
    }

    fn persist_system_auto_refresh(&self) {
        if let Some(runtime) = self.open_runtime() {
            let enabled = self.system_auto_refresh;
            let _ = runtime.update_settings_blocking(move |settings| {
                settings.auto_refresh = enabled;
                settings.auto_refresh_configured = true;
            });
        }
    }

    pub(super) fn system_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.model.selected().cloned();
        let online = selected.as_ref().is_some_and(NodeSummary::is_online);
        let runtime_open = self.is_runtime_open();
        let state = self.system_state.as_ref().filter(|state| {
            selected
                .as_ref()
                .is_some_and(|node| node.id == state.node_id)
        });
        let rich =
            online && (!runtime_open || state.is_some_and(|state| state.inventory.is_some()));

        let body = match selected.as_ref() {
            None => gate_panel(
                "未选择节点",
                "请先在主机页选择一个节点后再读取系统信息。",
                IconName::MonitorCog,
            ),
            Some(node) => {
                if !online {
                    gate_panel(
                        "节点离线 · 系统中心已锁定",
                        "当前节点处于离线状态，无法读取主机信息。返回主机页可切换节点。",
                        IconName::Lock,
                    )
                } else if !runtime_open {
                    self.system_preview_panel(cx)
                } else if let Some(state) = state {
                    self.system_body(state, cx)
                } else {
                    self.system_ready_panel(node, cx)
                }
            }
        };

        h_flex()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .h_full()
            .overflow_hidden()
            .bg(theme::canvas())
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .h_full()
                    .when(!rich, |this| this.px(px(20.)).pt(px(16.)).pb(px(16.)))
                    .child(body),
            )
            .child(self.session_rail(cx))
            .into_any_element()
    }

    pub(super) fn system_ready_panel(
        &self,
        node: &NodeSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(icon_tile(IconName::MonitorCog, theme::accent(), 48.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child(format!("读取 {} 的系统概览", node.name)),
            )
            .child(
                div()
                    .max_w(px(430.))
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .child("通过 SSH 执行只读命令采集主机名、系统版本、内核、负载、内存与根分区使用情况。"),
            )
            .child(
                Button::new("start-system-inventory")
                    .primary()
                    .h(px(34.))
                    .px(px(14.))
                    .rounded(px(8.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_system_for_selected(cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(
                                IconName::MonitorCog,
                                14.,
                                theme::primary_ink(),
                            ))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_semibold()
                                    .text_color(theme::primary_ink())
                                    .child("采集系统信息"),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn system_body(&self, state: &SystemState, cx: &mut Context<Self>) -> AnyElement {
        if let Some(inventory) = &state.inventory {
            let error = state.error.clone();
            return v_flex()
                .id("system-dashboard")
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .test_support()
                .when_some(error, |this, error| {
                    this.child(div().px(px(14.)).pt(px(10.)).child(notice_banner(
                        theme::danger(),
                        IconName::CircleAlert,
                        error,
                    )))
                })
                .child(self.system_dashboard(inventory, &state.node_name, Some(&state.node_id), cx))
                .into_any_element();
        }
        if state.loading {
            return gate_panel(
                "正在读取主机信息…",
                "通过 SSH 执行只读盘点命令。",
                IconName::MonitorCog,
            );
        }
        let error = state.error.clone().unwrap_or_else(|| "未知错误".to_owned());
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(icon_tile(IconName::CircleAlert, theme::danger(), 44.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child("无法读取主机信息"),
            )
            .child(
                div()
                    .max_w(px(460.))
                    .text_center()
                    .text_size(px(10.5))
                    .text_color(theme::danger())
                    .child(error),
            )
            .child(
                Button::new("system-retry")
                    .outline()
                    .h(px(30.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_system(cx)))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(theme::icon(IconName::RefreshCw, 12., theme::text_body()))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child("重试"),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl OrbitShell {
    pub(super) fn system_preview_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let preview = SystemInventory {
        hostname: "edge-gateway-01".to_owned(),
        os: "Debian GNU/Linux 12".to_owned(),
        kernel: "Linux 6.15.2".to_owned(),
        arch: "x86_64".to_owned(),
        cpu_cores: Some(8),
        uptime_seconds: Some(9 * 86_400 + 4 * 3_600 + 23 * 60),
        load_average: Some((0.42, 0.31, 0.25)),
        memory_total: Some(16 * 1024 * 1024 * 1024),
        memory_available: Some(9 * 1024 * 1024 * 1024 + 750 * 1024 * 1024),
        disk_total: Some(128 * 1024 * 1024 * 1024),
        disk_used: Some(60 * 1024 * 1024 * 1024),
        ip_addresses: vec!["10.0.12.8".to_owned(), "172.17.0.1".to_owned()],
        dns_servers: vec!["10.0.12.2".to_owned(), "1.1.1.1".to_owned()],
        routes: vec![
            RouteInfo {
                destination: "default".to_owned(),
                gateway: Some("10.0.12.1".to_owned()),
                interface: Some("eth0".to_owned()),
            },
            RouteInfo {
                destination: "10.0.12.0/24".to_owned(),
                gateway: None,
                interface: Some("eth0".to_owned()),
            },
        ],
        swap_total: Some(2 * 1024 * 1024 * 1024),
        swap_free: Some(1536 * 1024 * 1024),
        timezone: Some("Asia/Shanghai".to_owned()),
        ntp_synchronized: Some(true),
        current_time_utc: Some("2026-12-31T19:00:00Z".to_owned()),
        listening_ports: vec![
            ListeningPort {
                address: "0.0.0.0".to_owned(),
                port: 22,
            },
            ListeningPort {
                address: "0.0.0.0".to_owned(),
                port: 443,
            },
            ListeningPort {
                address: "127.0.0.1".to_owned(),
                port: 5432,
            },
        ],
        processes: vec![
            ProcessInfo {
                pid: 1201,
                cpu: "12.5".to_owned(),
                memory: "3.2".to_owned(),
                command: "nginx".to_owned(),
            },
            ProcessInfo {
                pid: 842,
                cpu: "4.0".to_owned(),
                memory: "1.5".to_owned(),
                command: "postgres".to_owned(),
            },
            ProcessInfo {
                pid: 512,
                cpu: "1.2".to_owned(),
                memory: "0.8".to_owned(),
                command: "sshd".to_owned(),
            },
        ],
        failed_units: Vec::new(),
        containers: vec![
            ContainerInfo {
                name: "gateway-proxy".to_owned(),
                image: "nginx:1.27".to_owned(),
                status: "Up 18 days".to_owned(),
            },
            ContainerInfo {
                name: "metrics-agent".to_owned(),
                image: "prom/node-exporter".to_owned(),
                status: "Up 18 days".to_owned(),
            },
        ],
        recent_logs: vec![
            "2026-12-31T18:58:04Z edge-gateway-01 systemd[1]: Started nginx.service.".to_owned(),
            "2026-12-31T18:57:51Z edge-gateway-01 sshd[2214]: Accepted publickey for deploy from 10.0.12.8".to_owned(),
            "2026-12-31T18:57:40Z edge-gateway-01 kernel: [12345.678] eth0: link up".to_owned(),
            "2026-12-31T18:56:59Z edge-gateway-01 dockerd[814]: Container gateway-proxy healthy".to_owned(),
        ],
    };
        v_flex()
            .id("system-preview")
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .test_support()
            .child(self.system_dashboard(&preview, "edge-gateway-01", None, cx))
            .into_any_element()
    }

    pub(super) fn system_dashboard(
        &self,
        inventory: &SystemInventory,
        fallback_name: &str,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hostname = text_or(&inventory.hostname, fallback_name);
        let os = text_or(&inventory.os, "未知系统");
        let kernel = text_or(&inventory.kernel, "未知内核");
        let arch = text_or(&inventory.arch, "未知架构");
        let uptime = inventory.uptime_seconds.map(format_uptime);

        let (cpu_value, cpu_suffix, cpu_badge, cpu_detail, cpu_meter) =
            match (inventory.cpu_cores, inventory.load_average) {
                (cores, Some((one, five, fifteen))) => {
                    let meter = cores.filter(|cores| *cores > 0).map(|cores| {
                        let ratio = one / cores as f32;
                        (ratio * 100.).clamp(0., 100.)
                    });
                    (
                        format!("{one:.2}"),
                        Some("1 分钟负载".to_owned()),
                        cores.map(|cores| format!("{cores} 核")),
                        format!("5m {five:.2} · 15m {fifteen:.2}"),
                        meter,
                    )
                }
                (Some(cores), None) => (
                    format!("{cores} 核"),
                    None,
                    None,
                    "负载均值不可用".to_owned(),
                    None,
                ),
                (None, None) => (
                    "—".to_owned(),
                    None,
                    None,
                    "未采集到处理器信息".to_owned(),
                    None,
                ),
            };

        let memory_used = inventory.memory_used();
        let memory_pct = memory_used
            .zip(inventory.memory_total)
            .and_then(|(used, total)| usage_percent(used, total));
        let memory_value = memory_used
            .map(format_size)
            .unwrap_or_else(|| "—".to_owned());
        let memory_suffix = inventory
            .memory_total
            .map(|total| format!("/ {}", format_size(total)));
        let memory_detail = match (memory_used, inventory.memory_available) {
            (Some(_), Some(available)) => format!("可用 {}", format_size(available)),
            _ => "未采集到内存信息".to_owned(),
        };

        let disk_pct = inventory
            .disk_used
            .zip(inventory.disk_total)
            .and_then(|(used, total)| usage_percent(used, total));
        let disk_value = inventory
            .disk_used
            .map(format_size)
            .unwrap_or_else(|| "—".to_owned());
        let disk_detail = match (inventory.disk_used, inventory.disk_total) {
            (Some(used), Some(total)) => format!(
                "{} · 余 {}",
                compact_size(total),
                compact_size(total.saturating_sub(used))
            ),
            _ => "未采集到根分区信息".to_owned(),
        };

        let header = h_flex()
            .w_full()
            .h(px(48.))
            .flex_shrink_0()
            .px(px(24.))
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(theme::hairline_soft())
            .child(theme::icon(IconName::Server, 16., theme::text_muted()))
            .child(
                div()
                    .text_size(px(15.))
                    .font_semibold()
                    .text_color(theme::text_strong())
                    .child("系统中心"),
            )
            .child(
                div()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(hostname.clone()),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(22.))
                    .px(px(7.))
                    .rounded(px(6.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::hairline_soft())
                    .child(theme::icon(IconName::ShieldCheck, 11., theme::success()))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child("只读盘点"),
                    ),
            )
            .child(div().w(px(1.)).h(px(14.)).bg(theme::hairline()))
            .child(system_tag(IconName::MonitorCog, &os, theme::text_muted()))
            .child(system_tag(
                IconName::CircuitBoard,
                &kernel,
                theme::text_muted(),
            ))
            .child(system_tag(IconName::Cpu, &arch, theme::text_muted()))
            .when_some(uptime.clone(), |this, uptime| {
                this.child(system_tag(
                    IconName::Clock,
                    &format!("已运行 {uptime}"),
                    theme::text_muted(),
                ))
            })
            .child(div().flex_1())
            .when(node_id.is_some(), |this| {
                this.child(
                    Button::new("system-auto-refresh")
                        .ghost()
                        .h(px(28.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_system_auto_refresh(cx);
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(5.))
                                .child(theme::icon(
                                    IconName::RefreshCw,
                                    12.,
                                    if self.system_auto_refresh {
                                        theme::success()
                                    } else {
                                        theme::text_muted()
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(if self.system_auto_refresh {
                                            theme::text_body()
                                        } else {
                                            theme::text_faint()
                                        })
                                        .child(if self.system_auto_refresh {
                                            "自动 · 5s"
                                        } else {
                                            "自动刷新"
                                        }),
                                ),
                        ),
                )
            })
            .when(node_id.is_some(), |this| {
                this.child(
                    Button::new("system-refresh")
                        .ghost()
                        .size(px(28.))
                        .rounded(px(6.))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_system(cx)))
                        .child(theme::icon(IconName::RefreshCw, 14., theme::text_muted())),
                )
            });

        let network_ips = inventory.ip_addresses.len();
        let network_ports = inventory.listening_ports.len();
        let metric_grid = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(10.))
            .child(
                h_flex()
                    .w_full()
                    .items_stretch()
                    .gap(px(10.))
                    .child(system_metric_card(MetricCard {
                        icon: IconName::Cpu,
                        title: "CPU",
                        value: cpu_value,
                        suffix: cpu_suffix,
                        detail: cpu_detail,
                        badge: cpu_badge,
                        meter: cpu_meter,
                        tone: theme::blue(),
                    }))
                    .child(system_metric_card(MetricCard {
                        icon: IconName::MemoryStick,
                        title: "内存",
                        value: memory_value,
                        suffix: memory_suffix,
                        detail: memory_detail,
                        badge: memory_pct.map(|pct| format!("{pct:.0}%")),
                        meter: memory_pct,
                        tone: theme::success(),
                    })),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_stretch()
                    .gap(px(10.))
                    .child(system_metric_card(MetricCard {
                        icon: IconName::HardDrive,
                        title: "系统盘",
                        value: disk_value,
                        suffix: None,
                        detail: disk_detail,
                        badge: disk_pct.map(|pct| format!("{pct:.0}%")),
                        meter: disk_pct,
                        tone: theme::warning(),
                    }))
                    .child(system_metric_card(MetricCard {
                        icon: IconName::Network,
                        title: "网络",
                        value: network_ips.to_string(),
                        suffix: Some("个地址".to_owned()),
                        detail: format!("{network_ports} 个监听端口"),
                        badge: None,
                        meter: None,
                        tone: theme::violet(),
                    })),
            );

        let network_row = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_stretch()
            .gap(px(10.))
            .child(system_panel(
                IconName::Network,
                "网络地址",
                theme::accent(),
                system_chip_rows(inventory.ip_addresses.clone(), "未采集到 IP 地址"),
            ))
            .child(system_panel(
                IconName::RadioTower,
                "监听端口",
                theme::text_body(),
                system_chip_rows(
                    inventory
                        .listening_ports
                        .iter()
                        .take(12)
                        .map(|port| format!("{}:{}", port.address, port.port))
                        .collect(),
                    "未采集到监听端口",
                ),
            ));

        let route_lines = inventory
            .routes
            .iter()
            .take(12)
            .map(|route| {
                let mut line = route.destination.clone();
                if let Some(gateway) = &route.gateway {
                    line.push_str(" → ");
                    line.push_str(gateway);
                }
                if let Some(interface) = &route.interface {
                    line.push_str(" · ");
                    line.push_str(interface);
                }
                line
            })
            .collect();

        let network_config_row = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_stretch()
            .gap(px(10.))
            .child(system_panel(
                IconName::Globe,
                "DNS 服务器",
                theme::accent(),
                system_chip_rows(inventory.dns_servers.clone(), "未采集到 DNS 配置"),
            ))
            .child(system_panel(
                IconName::Route,
                "路由表",
                theme::text_body(),
                system_line_rows(route_lines, "未采集到路由表", theme::text_body()),
            ));

        let swap_summary = match (inventory.swap_used(), inventory.swap_total) {
            (Some(_), Some(0)) => vec!["未启用 Swap".to_owned()],
            (Some(used), Some(total)) => vec![format!(
                "已用 {} / 总计 {}",
                format_size(used),
                format_size(total)
            )],
            _ => Vec::new(),
        };
        let mut time_summary = Vec::new();
        if let Some(timezone) = &inventory.timezone {
            time_summary.push(timezone.clone());
        }
        if let Some(synchronized) = inventory.ntp_synchronized {
            time_summary.push(if synchronized {
                "NTP 已同步".to_owned()
            } else {
                "NTP 未同步".to_owned()
            });
        }
        if let Some(now) = &inventory.current_time_utc {
            time_summary.push(format!("UTC {now}"));
        }

        let system_state_row = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_stretch()
            .gap(px(10.))
            .child(system_panel(
                IconName::MemoryStick,
                "Swap",
                theme::text_body(),
                system_line_rows(swap_summary, "未采集到 Swap 信息", theme::text_body()),
            ))
            .child(system_panel(
                IconName::Clock,
                "时间与 NTP",
                theme::text_body(),
                system_chip_rows(time_summary, "未采集到时间配置"),
            ));

        let services_row = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_stretch()
            .gap(px(10.))
            .child(system_panel(
                IconName::Server,
                "失败的 systemd 单元",
                theme::text_body(),
                self.system_failed_unit_rows(&inventory.failed_units, node_id, cx),
            ))
            .child(system_panel(
                IconName::Container,
                "Docker 容器",
                theme::accent(),
                self.system_container_rows(&inventory.containers, node_id, cx),
            ));

        let process_panel = system_panel(
            IconName::Activity,
            "高占用进程（Top 8）",
            theme::text_body(),
            system_process_rows(&inventory.processes),
        );

        let log_panel = system_panel(
            IconName::ScrollText,
            "最近系统日志",
            theme::text_body(),
            system_log_rows(&inventory.recent_logs),
        );

        let footer = h_flex()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(7.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(8.))
        .bg(theme::surface_raised())
        .border_1()
        .border_color(theme::hairline_soft())
        .child(theme::icon(IconName::ShieldCheck, 12., theme::text_muted()))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child("盘点通过只读命令完成；服务与容器启停重启必须二次确认，并在当前 SSH 用户权限下执行。"),
        );

        let facts = system_facts_card(vec![
            ("主机名", hostname),
            ("系统", os),
            ("内核", kernel),
            ("架构", arch),
            ("运行时间", uptime.unwrap_or_else(|| "—".to_owned())),
            (
                "负载",
                inventory
                    .load_average
                    .map(|(one, five, fifteen)| format!("{one:.2} / {five:.2} / {fifteen:.2}"))
                    .unwrap_or_else(|| "—".to_owned()),
            ),
            (
                "时区",
                inventory.timezone.clone().unwrap_or_else(|| "—".to_owned()),
            ),
        ]);

        let detail_caption = h_flex()
            .w_full()
            .h(px(22.))
            .items_center()
            .gap(px(7.))
            .child(theme::icon(IconName::Server, 13., theme::text_faint()))
            .child(
                div()
                    .text_size(px(12.))
                    .font_medium()
                    .text_color(theme::text_muted())
                    .child("主机详情"),
            );

        let monitor = v_flex()
            .id("system-monitor")
            .w(px(340.))
            .h_full()
            .flex_shrink_0()
            .overflow_y_scroll()
            .px(px(14.))
            .pt(px(14.))
            .pb(px(14.))
            .gap(px(10.))
            .border_l_1()
            .border_color(theme::hairline_soft())
            .bg(theme::canvas())
            .child(
                h_flex()
                    .w_full()
                    .h(px(22.))
                    .items_center()
                    .gap(px(7.))
                    .child(theme::icon(IconName::Activity, 13., theme::text_faint()))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child("监控"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme::text_faint())
                            .child(if node_id.is_some() {
                                "只读"
                            } else {
                                "预览"
                            }),
                    ),
            )
            .child(metric_grid)
            .child(facts)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(7.))
                    .pt(px(2.))
                    .child(theme::icon(IconName::Clock, 11., theme::text_faint()))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(if node_id.is_some() {
                                if self.system_auto_refresh {
                                    "自动刷新 · 每 5 秒 · 只读盘点"
                                } else {
                                    "手动刷新 · 只读盘点"
                                }
                            } else {
                                "预览示例数据 · 只读盘点"
                            }),
                    ),
            );

        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .overflow_hidden()
            .child(header)
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .id("system-detail")
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .h_full()
                            .overflow_y_scroll()
                            .px(px(24.))
                            .pt(px(14.))
                            .pb(px(16.))
                            .gap(px(10.))
                            .child(detail_caption)
                            .child(network_row)
                            .child(network_config_row)
                            .child(system_state_row)
                            .child(services_row)
                            .child(process_panel)
                            .child(log_panel)
                            .child(footer),
                    )
                    .child(monitor),
            )
            .into_any_element()
    }

    fn system_failed_unit_rows(
        &self,
        lines: &[String],
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if lines.is_empty() {
            return system_empty_line("无失败的单元（或未检测到 systemd）");
        }
        v_flex()
            .w_full()
            .gap(px(5.))
            .children(lines.iter().map(|line| {
                let unit = systemd_unit_from_line(line);
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.5))
                            .text_color(theme::danger())
                            .child(line.clone()),
                    )
                    .when_some(
                        node_id
                            .zip(unit)
                            .map(|(node_id, unit)| (node_id.to_owned(), unit)),
                        |this, (node_id, unit)| {
                            let operation = SystemOperation::RestartService { unit: unit.clone() };
                            this.child(
                                Button::new(format!("system-restart-{unit}"))
                                    .outline()
                                    .h(px(24.))
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.request_system_action(
                                            node_id.clone(),
                                            operation.clone(),
                                            cx,
                                        );
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(theme::text_body())
                                            .child("重启"),
                                    ),
                            )
                        },
                    )
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn system_container_rows(
        &self,
        containers: &[ContainerInfo],
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if containers.is_empty() {
            return system_empty_line("未检测到运行中的 Docker 容器");
        }
        v_flex()
            .w_full()
            .gap(px(5.))
            .children(containers.iter().map(|container| {
                let running =
                    container.status.starts_with("Up") || container.status.starts_with("running");
                let primary = if running {
                    SystemOperation::RestartContainer {
                        name: container.name.clone(),
                    }
                } else {
                    SystemOperation::StartContainer {
                        name: container.name.clone(),
                    }
                };
                let primary_label = if running { "重启" } else { "启动" };
                let primary_id = if running {
                    format!("system-container-restart-{}", container.name)
                } else {
                    format!("system-container-start-{}", container.name)
                };
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(container.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.))
                            .text_color(theme::text_faint())
                            .child(container.image.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child(container.status.clone()),
                    )
                    .when_some(node_id, |this, node_id| {
                        let node_id = node_id.to_owned();
                        let primary = primary.clone();
                        this.child(
                            Button::new(primary_id)
                                .outline()
                                .h(px(24.))
                                .px(px(7.))
                                .rounded(px(5.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.request_system_action(
                                        node_id.clone(),
                                        primary.clone(),
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_body())
                                        .child(primary_label),
                                ),
                        )
                    })
                    .when(running, |this| {
                        this.when_some(node_id, |this, node_id| {
                            let node_id = node_id.to_owned();
                            let operation = SystemOperation::StopContainer {
                                name: container.name.clone(),
                            };
                            this.child(
                                Button::new(format!("system-container-stop-{}", container.name))
                                    .ghost()
                                    .h(px(24.))
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.request_system_action(
                                            node_id.clone(),
                                            operation.clone(),
                                            cx,
                                        );
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(theme::danger())
                                            .child("停止"),
                                    ),
                            )
                        })
                    })
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn request_system_action(
        &mut self,
        node_id: String,
        operation: SystemOperation,
        cx: &mut Context<Self>,
    ) {
        let node_name = self
            .system_state
            .as_ref()
            .filter(|state| state.node_id == node_id)
            .map(|state| state.node_name.clone())
            .or_else(|| {
                self.model
                    .nodes
                    .iter()
                    .find(|node| node.id == node_id)
                    .map(|node| node.name.clone())
            })
            .unwrap_or_else(|| node_id.clone());
        self.command_palette = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.backup_dialog = None;
        self.forward_dialog = None;
        self.system_action = Some(SystemActionConfirm {
            node_id,
            node_name,
            operation,
            error: None,
            busy: false,
        });
        cx.notify();
    }

    pub(super) fn cancel_system_action(&mut self, cx: &mut Context<Self>) {
        if self
            .system_action
            .as_ref()
            .is_some_and(|action| action.busy)
        {
            return;
        }
        self.system_action = None;
        cx.notify();
    }

    pub(super) fn confirm_system_action(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let Some(action) = self.system_action.as_ref() else {
            return;
        };
        if action.busy {
            return;
        }
        let node_id = action.node_id.clone();
        let operation = action.operation.clone();
        if let Some(action) = self.system_action.as_mut() {
            action.busy = true;
            action.error = None;
        }
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { runtime.system_operation_blocking(&node_id, operation) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_system_action(result, cx);
            });
        })
        .detach();
    }

    fn finish_system_action(
        &mut self,
        result: Result<String, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        let Some(action) = self.system_action.as_mut() else {
            return;
        };
        action.busy = false;
        match result {
            Ok(message) => {
                let node_id = action.node_id.clone();
                self.system_action = None;
                self.model.activity = message;
                if self
                    .system_state
                    .as_ref()
                    .is_some_and(|state| state.node_id == node_id)
                {
                    self.load_system_inventory(node_id, cx);
                } else {
                    cx.notify();
                }
            }
            Err(error) => {
                let message = format!("系统操作失败 ({}): {error}", error.code());
                action.error = Some(message.clone());
                self.model.activity = message;
                cx.notify();
            }
        }
    }

    pub(super) fn system_action_overlay(
        &self,
        action: &SystemActionConfirm,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disruptive = matches!(
            action.operation,
            SystemOperation::StopService { .. }
                | SystemOperation::RestartService { .. }
                | SystemOperation::StopContainer { .. }
                | SystemOperation::RestartContainer { .. }
        );
        div()
            .id("system-action-dialog")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(500.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .p(px(20.))
                            .gap(px(12.))
                            .child(
                                h_flex()
                                    .gap(px(12.))
                                    .items_center()
                                    .child(icon_tile(
                                        IconName::MonitorCog,
                                        theme::warning(),
                                        38.,
                                    ))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(15.))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child("确认系统操作"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(theme::text_muted())
                                                    .child(action.node_name.clone()),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .rounded(px(8.))
                                    .bg(theme::surface_raised())
                                    .border_1()
                                    .border_color(theme::hairline_soft())
                                    .px(px(10.))
                                    .py(px(9.))
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(11.))
                                    .text_color(theme::text_body())
                                    .child(action.operation.label()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(if disruptive {
                                        theme::warning()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .child(if disruptive {
                                        "该操作可能短暂中断服务或容器连接；命令将直接在当前 SSH 用户权限下执行。"
                                    } else {
                                        "命令将在当前 SSH 用户权限下执行，失败时不会修改其他配置。"
                                    }),
                            )
                            .when_some(action.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .id("system-action-error")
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
                            .gap(px(8.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                Button::new("system-action-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .disabled(action.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_system_action(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("system-action-confirm")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .disabled(action.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_system_action(cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_semibold()
                                            .text_color(theme::accent_ink())
                                            .child(if action.busy {
                                                "执行中…"
                                            } else {
                                                "确认执行"
                                            }),
                                    ),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

fn system_panel(
    icon: IconName,
    title: &'static str,
    icon_tone: Hsla,
    body: AnyElement,
) -> AnyElement {
    v_flex()
        .flex_1()
        .min_w(px(0.))
        .gap(px(8.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::hairline_soft())
        .bg(theme::surface())
        .child(
            h_flex()
                .items_center()
                .gap(px(7.))
                .child(theme::icon(icon, 13., icon_tone))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_medium()
                        .text_color(theme::text_muted())
                        .child(title),
                ),
        )
        .child(body)
        .into_any_element()
}

fn system_empty_line(message: &'static str) -> AnyElement {
    div()
        .text_size(px(10.5))
        .text_color(theme::text_faint())
        .child(message)
        .into_any_element()
}

fn systemd_unit_from_line(line: &str) -> Option<String> {
    let unit = line.split_whitespace().next()?;
    let valid = unit.len() <= 128
        && unit.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'@' | b':' | b'-')
        })
        && [".service", ".socket", ".mount", ".timer", ".path", ".scope"]
            .iter()
            .any(|suffix| unit.ends_with(suffix));
    valid.then(|| unit.to_owned())
}

fn system_chip_rows(items: Vec<String>, empty: &'static str) -> AnyElement {
    if items.is_empty() {
        return system_empty_line(empty);
    }
    h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(6.))
        .children(items.into_iter().map(|label| {
            div()
                .px(px(6.))
                .py(px(2.))
                .rounded(px(5.))
                .bg(theme::surface_raised())
                .border_1()
                .border_color(theme::hairline_soft())
                .text_size(px(10.))
                .text_color(theme::text_body())
                .child(label)
                .into_any_element()
        }))
        .into_any_element()
}

fn system_line_rows(items: Vec<String>, empty: &'static str, tone: Hsla) -> AnyElement {
    if items.is_empty() {
        return system_empty_line(empty);
    }
    v_flex()
        .w_full()
        .gap(px(4.))
        .children(items.into_iter().map(|line| {
            div()
                .w_full()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(10.5))
                .text_color(tone)
                .child(line)
                .into_any_element()
        }))
        .into_any_element()
}

fn system_process_rows(processes: &[ProcessInfo]) -> AnyElement {
    if processes.is_empty() {
        return system_empty_line("未采集到进程信息");
    }
    v_flex()
        .w_full()
        .gap(px(4.))
        .children(processes.iter().map(|process| {
            h_flex()
                .w_full()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .w(px(44.))
                        .flex_shrink_0()
                        .text_right()
                        .text_size(px(10.))
                        .text_color(theme::text_faint())
                        .child(process.pid.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.))
                        .text_color(theme::text_body())
                        .child(process.command.clone()),
                )
                .child(
                    div()
                        .w(px(56.))
                        .flex_shrink_0()
                        .text_right()
                        .text_size(px(10.))
                        .text_color(theme::text_muted())
                        .child(format!("{}% CPU", process.cpu)),
                )
                .child(
                    div()
                        .w(px(56.))
                        .flex_shrink_0()
                        .text_right()
                        .text_size(px(10.))
                        .text_color(theme::text_faint())
                        .child(format!("{}% MEM", process.memory)),
                )
                .into_any_element()
        }))
        .into_any_element()
}

fn system_log_rows(logs: &[String]) -> AnyElement {
    if logs.is_empty() {
        return system_empty_line("未采集到系统日志（journalctl 与常见日志文件均不可用）");
    }
    let start = logs.len().saturating_sub(10);
    v_flex()
        .w_full()
        .gap(px(4.))
        .children(logs[start..].iter().map(|line| {
            div()
                .w_full()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(9.5))
                .text_color(theme::text_muted())
                .child(line.clone())
                .into_any_element()
        }))
        .into_any_element()
}

pub(super) fn system_tag(icon: IconName, label: &str, icon_tone: Hsla) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(5.))
        .h(px(22.))
        .px(px(7.))
        .rounded(px(6.))
        .bg(theme::surface_raised())
        .border_1()
        .border_color(theme::hairline_soft())
        .child(theme::icon(icon, 11., icon_tone))
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::text_body())
                .child(label.to_owned()),
        )
        .into_any_element()
}

pub(super) struct MetricCard {
    icon: IconName,
    title: &'static str,
    value: String,
    suffix: Option<String>,
    detail: String,
    badge: Option<String>,
    meter: Option<f32>,
    tone: Hsla,
}

pub(super) fn system_metric_card(card: MetricCard) -> AnyElement {
    let MetricCard {
        icon,
        title,
        value,
        suffix,
        detail,
        badge,
        meter,
        tone,
    } = card;
    v_flex()
        .flex_1()
        .min_w(px(0.))
        .gap(px(6.))
        .px(px(12.))
        .py(px(11.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::hairline_soft())
        .bg(theme::surface())
        .child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .child(theme::icon(icon, 13., tone))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::text_muted())
                        .child(title),
                )
                .child(div().flex_1())
                .when_some(badge, |this, label| {
                    this.child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_faint())
                            .child(label),
                    )
                }),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(5.))
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(21.))
                        .font_semibold()
                        .text_color(tone)
                        .child(value),
                )
                .when_some(suffix, |this, suffix| {
                    this.child(
                        div()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.5))
                            .text_color(theme::text_faint())
                            .child(suffix),
                    )
                }),
        )
        .child(
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.))
                .text_color(theme::text_muted())
                .child(detail),
        )
        .when_some(meter, |this, percent| {
            this.child(
                div()
                    .w_full()
                    .h(px(4.))
                    .rounded(px(999.))
                    .bg(theme::surface_inset())
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(relative((percent / 100.).clamp(0., 1.)))
                            .rounded(px(999.))
                            .bg(tone),
                    ),
            )
        })
        .into_any_element()
}

fn system_facts_card(rows: Vec<(&'static str, String)>) -> AnyElement {
    v_flex()
        .w_full()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(4.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::hairline_soft())
        .bg(theme::surface())
        .children(rows.into_iter().map(|(label, value)| {
            h_flex()
                .w_full()
                .h(px(28.))
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .min_w(px(0.))
                        .max_w(px(200.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.5))
                        .text_color(theme::text_body())
                        .child(value),
                )
        }))
        .into_any_element()
}

pub(super) fn usage_percent(used: u64, total: u64) -> Option<f32> {
    if total == 0 {
        None
    } else {
        Some(((used as f64 / total as f64) * 100.).clamp(0., 100.) as f32)
    }
}

fn compact_size(bytes: u64) -> String {
    format_size(bytes).replace(".0 ", " ")
}

pub(super) fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        if hours > 0 {
            format!("{days} 天 {hours} 小时")
        } else {
            format!("{days} 天")
        }
    } else if hours > 0 {
        if minutes > 0 {
            format!("{hours} 小时 {minutes} 分钟")
        } else {
            format!("{hours} 小时")
        }
    } else if minutes > 0 {
        format!("{minutes} 分钟")
    } else {
        format!("{seconds} 秒")
    }
}

pub(super) fn text_or(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

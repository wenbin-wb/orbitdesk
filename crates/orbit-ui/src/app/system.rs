//! 系统中心：SSH 只读盘点仪表盘与预览。

use super::*;

#[derive(Clone)]
pub(super) struct NetworkConfigEditor {
    pub(super) node_id: String,
    pub(super) node_name: String,
    pub(super) interface: String,
    pub(super) backend: orbit_runtime::NetworkConfigBackend,
    pub(super) profile_input: Option<Entity<InputState>>,
    pub(super) addresses_input: Entity<InputState>,
    pub(super) gateway_input: Entity<InputState>,
    pub(super) dns_input: Entity<InputState>,
    pub(super) dhcp: bool,
    pub(super) error: Option<String>,
}

#[derive(Default)]
pub(super) struct SystemControls {
    pub(super) compose: ComposeSnapshotUi,
    pub(super) mount_editor: Option<MountEditor>,
    pub(super) timezone_editor: Option<TimezoneEditor>,
}

impl SystemControls {
    fn clear_for_node(&mut self, node_id: &str) {
        if self.compose.node_id != node_id {
            self.compose = ComposeSnapshotUi {
                node_id: node_id.to_owned(),
                ..ComposeSnapshotUi::default()
            };
        }
        self.mount_editor = None;
        self.timezone_editor = None;
    }
}

#[derive(Default)]
pub(super) struct ComposeSnapshotUi {
    pub(super) node_id: String,
    pub(super) busy_project: Option<String>,
    pub(super) error: Option<(String, String)>,
    pub(super) diff: Option<orbit_runtime::ComposeSnapshotDiff>,
    pub(super) notice: Option<(String, String)>,
    pub(super) preview_snapshots: Vec<orbit_runtime::ComposeSnapshotSummary>,
    pub(super) preview_active: Option<(String, String)>,
}

#[derive(Clone)]
pub(super) struct MountEditor {
    pub(super) node_id: String,
    pub(super) node_name: String,
    pub(super) source_input: Entity<InputState>,
    pub(super) target_input: Entity<InputState>,
    pub(super) filesystem_input: Entity<InputState>,
    pub(super) error: Option<String>,
}

#[derive(Clone)]
pub(super) struct TimezoneEditor {
    pub(super) node_id: String,
    pub(super) node_name: String,
    pub(super) current_timezone: Option<String>,
    pub(super) timezone_input: Entity<InputState>,
    pub(super) error: Option<String>,
}

impl OrbitShell {
    pub(super) fn open_system_for_selected(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.model.selected().cloned() else {
            return;
        };
        if !node.supports_ssh_features() {
            self.system_state = None;
            self.model.activity = format!(
                "{} 使用 {}，不支持系统中心；该功能仅适用于 SSH 节点",
                node.name,
                node.protocol.label()
            );
            cx.notify();
            return;
        }
        if !node.is_online() {
            self.model.activity = format!("{} 当前离线，无法读取系统信息", node.name);
            cx.notify();
            return;
        }
        if !self.is_runtime_open() {
            return;
        }
        if self
            .network_config_editor
            .as_ref()
            .is_some_and(|editor| editor.node_id != node.id)
        {
            self.network_config_editor = None;
            self.system_action = None;
        }
        self.system_controls.clear_for_node(&node.id);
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
        let task = cx.background_executor().spawn(async move {
            let inventory = runtime.system_inventory_blocking(&task_node_id)?;
            let monitor_error = runtime
                .system_monitor_record_blocking(&task_node_id, &inventory)
                .err();
            Ok::<_, RuntimeError>((inventory, monitor_error))
        });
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
                    Ok((inventory, monitor_error)) => {
                        let summary = if inventory.hostname.is_empty() {
                            state.node_name.clone()
                        } else {
                            inventory.hostname.clone()
                        };
                        let message = format!("已读取 {summary} 的系统概览");
                        state.inventory = Some(inventory);
                        state.error = monitor_error.map(|error| {
                            format!("系统监控历史写入失败 ({}): {error}", error.code())
                        });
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
                if !node.supports_ssh_features() {
                    div()
                        .id("system-protocol-gate")
                        .size_full()
                        .child(gate_panel(
                            "协议不支持 · 系统中心已禁用",
                            "系统盘点通过 SSH 执行，仅支持 SSH 节点；FTP、FTPS 与 Telnet 不提供系统中心。",
                            IconName::Lock,
                        ))
                        .test_support()
                        .into_any_element()
                } else if !online {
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
        connections: vec![
            orbit_runtime::NetworkConnection {
                protocol: "tcp".to_owned(),
                state: "ESTAB".to_owned(),
                local: "10.0.12.8:22".to_owned(),
                peer: "10.0.12.20:51422".to_owned(),
                process: "users:((\"sshd\",pid=2214,fd=4))".to_owned(),
            },
            orbit_runtime::NetworkConnection {
                protocol: "tcp".to_owned(),
                state: "LISTEN".to_owned(),
                local: "0.0.0.0:443".to_owned(),
                peer: "0.0.0.0:*".to_owned(),
                process: "users:((\"nginx\",pid=1201,fd=9))".to_owned(),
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
        services: vec![
            orbit_runtime::ServiceInfo {
                unit: "nginx.service".to_owned(),
                load: "loaded".to_owned(),
                active: "active".to_owned(),
                sub: "running".to_owned(),
                description: "A high performance web server".to_owned(),
            },
            orbit_runtime::ServiceInfo {
                unit: "postgresql.service".to_owned(),
                load: "loaded".to_owned(),
                active: "active".to_owned(),
                sub: "running".to_owned(),
                description: "PostgreSQL database server".to_owned(),
            },
            orbit_runtime::ServiceInfo {
                unit: "docker.service".to_owned(),
                load: "loaded".to_owned(),
                active: "inactive".to_owned(),
                sub: "dead".to_owned(),
                description: "Docker Application Container Engine".to_owned(),
            },
        ],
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
        lvm_physical_volumes: vec![orbit_runtime::LvmPhysicalVolume {
            device: "/dev/vdb".to_owned(),
            volume_group: "vg-data".to_owned(),
            size: 512 * 1024 * 1024 * 1024,
            free: 64 * 1024 * 1024 * 1024,
        }],
        lvm_volume_groups: vec![orbit_runtime::LvmVolumeGroup {
            name: "vg-data".to_owned(),
            size: 512 * 1024 * 1024 * 1024,
            free: 64 * 1024 * 1024 * 1024,
            physical_volumes: 1,
            logical_volumes: 1,
        }],
        lvm_logical_volumes: vec![orbit_runtime::LvmLogicalVolume {
            name: "data".to_owned(),
            volume_group: "vg-data".to_owned(),
            size: 448 * 1024 * 1024 * 1024,
            attributes: "-wi-a-----".to_owned(),
            path: "/dev/vg-data/data".to_owned(),
        }],
        luks_volumes: vec![orbit_runtime::LuksVolume {
            name: "luks-backup".to_owned(),
            kind: "crypt".to_owned(),
            filesystem: "LVM2_member".to_owned(),
            size: 256 * 1024 * 1024 * 1024,
            mountpoint: String::new(),
        }],
        compose_projects: vec![orbit_runtime::ComposeProject {
            name: "edge-stack".to_owned(),
            status: "running(2)".to_owned(),
            config_files: "/srv/edge/compose.yaml".to_owned(),
        }],
        network_backends: vec![
            "netplan|/etc/netplan/90-orbitdesk-eth0.yaml".to_owned(),
            "NetworkManager|nmcli 已启用".to_owned(),
            "systemd-networkd|networkctl 已启用".to_owned(),
        ],
        threads: vec![
            orbit_runtime::ThreadInfo {
                pid: 1201,
                parent_pid: 1,
                tid: 1201,
                cpu: "12.5".to_owned(),
                state: "Sl".to_owned(),
                command: "nginx".to_owned(),
            },
            orbit_runtime::ThreadInfo {
                pid: 1201,
                parent_pid: 1,
                tid: 1208,
                cpu: "1.8".to_owned(),
                state: "Sl".to_owned(),
                command: "nginx".to_owned(),
            },
        ],
        mounts: vec![
            orbit_runtime::MountInfo {
                source: "/dev/vda1".to_owned(),
                fs_type: "ext4".to_owned(),
                target: "/".to_owned(),
                size: Some(128 * 1024 * 1024 * 1024),
                used: Some(60 * 1024 * 1024 * 1024),
                available: Some(68 * 1024 * 1024 * 1024),
                usage_percent: Some(47),
                read_only: false,
                inodes: Some(8_388_608),
                inodes_used: Some(512_000),
                inodes_percent: Some(6),
            },
            orbit_runtime::MountInfo {
                source: "/dev/vdb1".to_owned(),
                fs_type: "xfs".to_owned(),
                target: "/mnt/data".to_owned(),
                size: Some(512 * 1024 * 1024 * 1024),
                used: Some(370 * 1024 * 1024 * 1024),
                available: Some(142 * 1024 * 1024 * 1024),
                usage_percent: Some(72),
                read_only: false,
                inodes: Some(16_777_216),
                inodes_used: Some(1_048_576),
                inodes_percent: Some(6),
            },
            orbit_runtime::MountInfo {
                source: "/dev/vdc1".to_owned(),
                fs_type: "ext4".to_owned(),
                target: "/mnt/archive".to_owned(),
                size: Some(256 * 1024 * 1024 * 1024),
                used: Some(200 * 1024 * 1024 * 1024),
                available: Some(56 * 1024 * 1024 * 1024),
                usage_percent: Some(78),
                read_only: true,
                inodes: None,
                inodes_used: None,
                inodes_percent: None,
            },
        ],
        swap_devices: vec![orbit_runtime::SwapDevice {
            path: "/swapfile".to_owned(),
            kind: "file".to_owned(),
            size: 2 * 1024 * 1024 * 1024,
            used: 512 * 1024 * 1024,
        }],
        recent_logs: vec![
            "2026-12-31T18:58:04Z edge-gateway-01 systemd[1]: Started nginx.service.".to_owned(),
            "2026-12-31T18:57:51Z edge-gateway-01 sshd[2214]: Accepted publickey for deploy from 10.0.12.8".to_owned(),
            "2026-12-31T18:57:40Z edge-gateway-01 kernel: [12345.678] eth0: link up".to_owned(),
            "2026-12-31T18:56:59Z edge-gateway-01 dockerd[814]: Container gateway-proxy healthy".to_owned(),
        ],
        captured_at_unix: Some(preview_monitor_now()),
        cpu_total_ticks: Some(22_000_000),
        cpu_idle_ticks: Some(17_500_000),
        network_rx_bytes: Some(8_200_000_000),
        network_tx_bytes: Some(3_400_000_000),
        network_interfaces: vec![
            orbit_runtime::NetworkInterfaceConfig {
                name: "eth0".to_owned(),
                state: "UP".to_owned(),
                mac_address: Some("52:54:00:12:34:56".to_owned()),
                mtu: Some(1500),
                addresses: vec!["10.0.12.8/24".to_owned(), "fd00:12::8/64".to_owned()],
                gateway: Some("10.0.12.1".to_owned()),
                dns_servers: vec!["10.0.12.2".to_owned(), "1.1.1.1".to_owned()],
                dhcp: Some(false),
                backend: Some("netplan".to_owned()),
                profile: None,
                config_file: Some("/etc/netplan/90-orbitdesk-eth0.yaml".to_owned()),
                parent: None,
                vlan_id: None,
            },
            orbit_runtime::NetworkInterfaceConfig {
                name: "eth1".to_owned(),
                state: "UP".to_owned(),
                mac_address: Some("52:54:00:65:43:21".to_owned()),
                mtu: Some(1500),
                addresses: vec!["172.17.0.10/24".to_owned()],
                gateway: None,
                dns_servers: vec!["1.1.1.1".to_owned()],
                dhcp: Some(true),
                backend: Some("NetworkManager".to_owned()),
                profile: Some("lan-uplink".to_owned()),
                config_file: None,
                parent: None,
                vlan_id: None,
            },
            orbit_runtime::NetworkInterfaceConfig {
                name: "eth0.120".to_owned(),
                state: "UP".to_owned(),
                mac_address: Some("52:54:00:12:34:56".to_owned()),
                mtu: Some(1500),
                addresses: vec!["10.120.0.2/24".to_owned()],
                gateway: None,
                dns_servers: vec!["10.0.12.2".to_owned()],
                dhcp: Some(false),
                backend: Some("netplan".to_owned()),
                profile: None,
                config_file: Some("/etc/netplan/90-orbitdesk-eth0.120.yaml".to_owned()),
                parent: Some("eth0".to_owned()),
                vlan_id: Some(120),
            },
        ],
        network_vlans: vec![orbit_runtime::NetworkVlan {
            interface: "eth0.120".to_owned(),
            parent: "eth0".to_owned(),
            vlan_id: 120,
        }],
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
        let monitor_snapshot = match node_id {
            Some(node_id) => self
                .open_runtime()
                .and_then(|runtime| runtime.system_monitor_snapshot_blocking(node_id).ok())
                .unwrap_or_default(),
            None => preview_monitor_snapshot(inventory),
        };
        let monitor_overview = if node_id.is_some() {
            self.open_runtime()
                .and_then(|runtime| runtime.system_monitor_overview_blocking().ok())
                .unwrap_or_default()
        } else {
            preview_monitor_overview(&monitor_snapshot)
        };
        let active_alert_count = monitor_overview.active_alert_count;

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
                            .child("盘点 · 受控操作"),
                    ),
            )
            .when(active_alert_count > 0, |this| {
                this.child(
                    h_flex()
                        .id("system-alert-summary")
                        .items_center()
                        .gap(px(5.))
                        .h(px(22.))
                        .px(px(7.))
                        .rounded(px(6.))
                        .bg(theme::warning().opacity(0.12))
                        .border_1()
                        .border_color(theme::warning().opacity(0.35))
                        .child(theme::icon(IconName::CircleAlert, 11., theme::warning()))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_medium()
                                .text_color(theme::warning())
                                .child(format!("{active_alert_count} 条告警")),
                        )
                        .test_support(),
                )
            })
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
            ))
            .child(system_panel(
                IconName::Settings,
                "网络配置后端",
                theme::accent(),
                system_line_rows(
                    inventory.network_backends.clone(),
                    "未检测到网络配置后端",
                    theme::text_body(),
                ),
            ));
        let connections_panel = self.system_connections_panel(inventory);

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
            .child(self.system_swap_panel(inventory, swap_summary, node_id, cx))
            .child(self.system_time_panel(&time_summary, inventory, node_id, cx));

        let storage_panel = self.system_storage_panel(inventory, node_id, cx);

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
        let compose_panel = (!inventory.compose_projects.is_empty())
            .then(|| self.system_compose_panel(inventory, node_id, cx));
        let service_panel = self.system_service_panel(inventory, node_id, cx);

        let process_panel =
            self.system_process_panel(&inventory.processes, &inventory.threads, node_id, cx);

        let log_panel = self.system_log_panel(inventory, cx);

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
                .child("盘点通过只读命令完成；服务、容器、挂载点与 Swap 操作必须二次确认，并在当前 SSH 用户权限下执行。"),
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
                            .child(self.system_network_configuration_panel(inventory, node_id, cx))
                            .child(self.system_monitoring_panel(
                                &monitor_snapshot,
                                &monitor_overview,
                                node_id,
                                cx,
                            ))
                            .child(log_panel)
                            .child(connections_panel)
                            .child(system_state_row)
                            .child(storage_panel)
                            .child(services_row)
                            .when_some(compose_panel, |this, panel| this.child(panel))
                            .child(service_panel)
                            .child(process_panel)
                            .child(footer)
                            .test_support(),
                    )
                    .child(monitor),
            )
            .into_any_element()
    }

    fn system_connections_panel(&self, inventory: &SystemInventory) -> AnyElement {
        let body = if inventory.connections.is_empty() {
            system_empty_line("未采集到网络连接（或当前用户权限不足）")
        } else {
            let total = inventory.connections.len();
            v_flex()
                .id("system-connection-list")
                .w_full()
                .gap(px(5.))
                .child(
                    h_flex().w_full().items_center().child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child(format!("显示 {} / {} 条连接", total.min(24), total)),
                    ),
                )
                .children(inventory.connections.iter().take(24).enumerate().map(
                    |(index, connection)| {
                        let state_color = match connection.state.as_str() {
                            "ESTAB" | "LISTEN" => theme::success(),
                            "SYN-SENT" | "SYN-RECV" => theme::warning(),
                            _ => theme::text_muted(),
                        };
                        h_flex()
                            .id(format!("system-connection-{index}"))
                            .w_full()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                div()
                                    .w(px(42.))
                                    .flex_shrink_0()
                                    .text_size(px(9.5))
                                    .font_medium()
                                    .text_color(theme::accent())
                                    .child(connection.protocol.to_ascii_uppercase()),
                            )
                            .child(
                                div()
                                    .w(px(58.))
                                    .flex_shrink_0()
                                    .text_size(px(9.5))
                                    .text_color(state_color)
                                    .child(connection.state.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family("monospace")
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child(format!("{} → {}", connection.local, connection.peer)),
                            )
                            .when(!connection.process.is_empty(), |this| {
                                this.child(
                                    div()
                                        .max_w(px(190.))
                                        .flex_shrink(1.)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_faint())
                                        .child(connection.process.clone()),
                                )
                            })
                            .into_any_element()
                    },
                ))
                .into_any_element()
        };
        system_panel(IconName::Network, "网络连接", theme::violet(), body)
    }

    fn system_network_configuration_panel(
        &self,
        inventory: &SystemInventory,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let backend_chips = if inventory.network_backends.is_empty() {
            vec!["未检测到网络配置后端".to_owned()]
        } else {
            inventory.network_backends.clone()
        };
        let mut body = v_flex()
            .id("system-network-config")
            .w_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child("有效接口配置、VLAN 与受控应用边界（不回显密钥或配置文件正文）"),
                    )
                    .child(system_tag(
                        IconName::ShieldCheck,
                        "快照 · 校验 · 90s 自动回滚",
                        theme::success(),
                    )),
            )
            .child(
                h_flex()
                    .id("system-network-backends")
                    .w_full()
                    .flex_wrap()
                    .gap(px(5.))
                    .children(
                        backend_chips.into_iter().map(|backend| {
                            system_tag(IconName::Settings, &backend, theme::accent())
                        }),
                    )
                    .test_support(),
            );
        if inventory.network_interfaces.is_empty() {
            body = body.child(system_empty_line(
                "未采集到结构化接口配置；旧版或受限环境仅展示上方全局地址/DNS",
            ));
        } else {
            body = body.children(
                inventory
                    .network_interfaces
                    .iter()
                    .take(16)
                    .enumerate()
                    .map(|(index, interface)| {
                        let can_edit = network_apply_backend(interface).is_some();
                        let interface_name = interface.name.clone();
                        let state_tone = match interface.state.as_str() {
                            "UP" | "connected" => theme::success(),
                            "DOWN" | "DORMANT" => theme::danger(),
                            _ => theme::text_muted(),
                        };
                        let addresses = if interface.addresses.is_empty() {
                            "无全局地址".to_owned()
                        } else {
                            interface.addresses.join(" · ")
                        };
                        let mut management = interface
                            .backend
                            .clone()
                            .unwrap_or_else(|| "未知后端".to_owned());
                        if let Some(profile) = &interface.profile {
                            management.push_str(" · ");
                            management.push_str(profile);
                        }
                        let mut detail = Vec::new();
                        if let Some(gateway) = &interface.gateway {
                            detail.push(format!("网关 {gateway}"));
                        }
                        if !interface.dns_servers.is_empty() {
                            detail.push(format!("DNS {}", interface.dns_servers.join(", ")));
                        }
                        if let (Some(parent), Some(vlan_id)) =
                            (&interface.parent, interface.vlan_id)
                        {
                            detail.push(format!("VLAN {vlan_id} · 父接口 {parent}"));
                        }
                        if let Some(config_file) = &interface.config_file {
                            detail.push(config_file.clone());
                        }
                        let mut hardware = Vec::new();
                        if let Some(mac) = &interface.mac_address {
                            hardware.push(mac.clone());
                        }
                        if let Some(mtu) = interface.mtu {
                            hardware.push(format!("MTU {mtu}"));
                        }
                        v_flex()
                            .id(format!("system-network-interface-{index}"))
                            .w_full()
                            .gap(px(5.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme::hairline_soft())
                            .bg(theme::surface())
                            .px(px(9.))
                            .py(px(7.))
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(div().size(px(7.)).rounded(px(999.)).bg(state_tone))
                                    .child(
                                        div()
                                            .font_family("monospace")
                                            .text_size(px(11.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child(interface.name.clone()),
                                    )
                                    .child(system_tag(
                                        IconName::Network,
                                        if interface.state.is_empty() {
                                            "未知"
                                        } else {
                                            interface.state.as_str()
                                        },
                                        state_tone,
                                    ))
                                    .when_some(interface.dhcp, |this, dhcp| {
                                        this.child(system_tag(
                                            IconName::Globe,
                                            if dhcp { "DHCP" } else { "静态" },
                                            if dhcp {
                                                theme::accent()
                                            } else {
                                                theme::text_muted()
                                            },
                                        ))
                                    })
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .max_w(px(300.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(9.5))
                                            .text_color(theme::text_faint())
                                            .child(management),
                                    )
                                    .when_some(node_id.map(str::to_owned), |this, node_id| {
                                        this.child(
                                            Button::new(format!("system-network-edit-{index}"))
                                                .outline()
                                                .h(px(24.))
                                                .px(px(7.))
                                                .rounded(px(5.))
                                                .disabled(!can_edit)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.open_network_config_editor(
                                                            node_id.clone(),
                                                            interface_name.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .label(if can_edit { "配置" } else { "只读" }),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .font_family("monospace")
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child(addresses),
                            )
                            .when(!detail.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_size(px(9.5))
                                        .line_height(px(14.))
                                        .text_color(theme::text_muted())
                                        .child(detail.join(" · ")),
                                )
                            })
                            .when(!hardware.is_empty(), |this| {
                                this.child(
                                    div()
                                        .font_family("monospace")
                                        .text_size(px(9.))
                                        .text_color(theme::text_faint())
                                        .child(hardware.join(" · ")),
                                )
                            })
                            .test_support()
                            .into_any_element()
                    }),
            );
        }
        body = body.child(
            div()
                .text_size(px(9.5))
                .line_height(px(14.))
                .text_color(theme::text_faint())
                .child("受控网络应用仅允许写入 OrbitDesk 专属配置并在失联时回滚；需要 root、受支持的后端且不允许覆盖其他文件管理的接口。"),
        );
        system_panel(
            IconName::Settings,
            "有效网络配置",
            theme::accent(),
            body.test_support().into_any_element(),
        )
    }

    pub(super) fn open_network_config_editor(
        &mut self,
        node_id: String,
        interface_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .system_state
            .as_ref()
            .filter(|state| state.node_id == node_id)
        else {
            self.model.activity = "请先完成当前节点的系统盘点后再配置网络".to_owned();
            cx.notify();
            return;
        };
        let Some(interface) = state
            .inventory
            .as_ref()
            .and_then(|inventory| {
                inventory
                    .network_interfaces
                    .iter()
                    .find(|interface| interface.name == interface_name)
            })
            .cloned()
        else {
            self.model.activity = "目标网络接口已不存在，请刷新系统盘点".to_owned();
            cx.notify();
            return;
        };
        let Some(backend) = network_apply_backend(&interface) else {
            self.model.activity = format!(
                "{} 当前后端不支持安全受控应用，请手动配置或迁移到 NetworkManager、netplan、systemd-networkd",
                interface.name
            );
            cx.notify();
            return;
        };
        let initial_dhcp = interface.dhcp.unwrap_or(interface.addresses.is_empty());
        let addresses = interface.addresses.join(", ");
        let gateway = interface.gateway.clone().unwrap_or_default();
        let dns = interface.dns_servers.join(", ");
        let profile = interface.profile.clone().unwrap_or_default();
        let node_name = state.node_name.clone();

        let addresses_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("10.0.0.10/24, 2001:db8::10/64（不混合协议族）")
        });
        addresses_input.update(cx, |state, cx| state.set_value(addresses, window, cx));
        let gateway_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("可选，例如 10.0.0.1"));
        gateway_input.update(cx, |state, cx| state.set_value(gateway, window, cx));
        let dns_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("可选，例如 1.1.1.1, 2606:4700:4700::1111")
        });
        dns_input.update(cx, |state, cx| state.set_value(dns, window, cx));
        let profile_input =
            (backend == orbit_runtime::NetworkConfigBackend::NetworkManager).then(|| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx).placeholder("已有 NetworkManager 连接名称")
                });
                input.update(cx, |state, cx| state.set_value(profile, window, cx));
                input
            });
        if let Some(input) = profile_input.as_ref() {
            input.update(cx, |state, cx| state.focus(window, cx));
        } else if !initial_dhcp {
            addresses_input.update(cx, |state, cx| state.focus(window, cx));
        }
        self.command_palette = None;
        self.system_action = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.forward_dialog = None;
        self.proxy_dialog = None;
        self.network_config_editor = Some(NetworkConfigEditor {
            node_id,
            node_name,
            interface: interface.name,
            backend,
            profile_input,
            addresses_input,
            gateway_input,
            dns_input,
            dhcp: initial_dhcp,
            error: None,
        });
        self.model.activity = "正在编辑受控网络配置；提交前不会修改远端主机".to_owned();
        cx.notify();
    }

    pub(super) fn close_network_config_editor(&mut self, cx: &mut Context<Self>) {
        if self
            .system_action
            .as_ref()
            .is_some_and(|action| action.busy)
        {
            return;
        }
        self.network_config_editor = None;
        self.system_action = None;
        cx.notify();
    }

    fn set_network_editor_dhcp(&mut self, dhcp: bool, cx: &mut Context<Self>) {
        if let Some(editor) = self.network_config_editor.as_mut() {
            editor.dhcp = dhcp;
            editor.error = None;
        }
        cx.notify();
    }

    fn review_network_config(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.network_config_editor.as_ref() else {
            return;
        };
        let node_id = editor.node_id.clone();
        let interface = editor.interface.clone();
        let backend = editor.backend;
        let connection_name = editor
            .profile_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .filter(|value| !value.is_empty());
        let address = if editor.dhcp {
            orbit_runtime::NetworkAddressConfig::Dhcp
        } else {
            orbit_runtime::NetworkAddressConfig::Static {
                addresses: split_network_editor_values(&editor.addresses_input.read(cx).value()),
                gateway: {
                    let value = editor.gateway_input.read(cx).value().trim().to_owned();
                    (!value.is_empty()).then_some(value)
                },
                dns_servers: split_network_editor_values(&editor.dns_input.read(cx).value()),
            }
        };
        let plan = orbit_runtime::NetworkApplyPlan {
            backend,
            interface,
            connection_name,
            address,
        };
        if let Err(error) = orbit_runtime::validate_network_apply_plan(&plan) {
            if let Some(editor) = self.network_config_editor.as_mut() {
                editor.error = Some(error.to_string());
            }
            cx.notify();
            return;
        }
        if let Some(editor) = self.network_config_editor.as_mut() {
            editor.error = None;
        }
        self.request_system_action(node_id, SystemOperation::ApplyNetworkConfig(plan), cx);
    }

    pub(super) fn network_config_editor_overlay(
        &self,
        editor: &NetworkConfigEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let backend_name = editor.backend.label();
        div()
            .id("network-config-editor")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(570.))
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
                                    .items_center()
                                    .gap(px(12.))
                                    .child(icon_tile(IconName::Network, theme::accent(), 38.))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(15.))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child("受控网络配置"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(theme::text_muted())
                                                    .child(format!(
                                                        "{} · {}",
                                                        editor.node_name, editor.interface
                                                    )),
                                            ),
                                    )
                                    .child(system_tag(
                                        IconName::Settings,
                                        backend_name,
                                        theme::accent(),
                                    )),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_medium()
                                            .text_color(theme::text_muted())
                                            .child("地址来源"),
                                    )
                                    .child(
                                        Button::new("network-editor-mode-dhcp")
                                            .secondary()
                                            .h(px(28.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .disabled(editor.dhcp)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_network_editor_dhcp(true, cx);
                                            }))
                                            .label("DHCP / 自动"),
                                    )
                                    .child(
                                        Button::new("network-editor-mode-static")
                                            .secondary()
                                            .h(px(28.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .disabled(!editor.dhcp)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_network_editor_dhcp(false, cx);
                                            }))
                                            .label("静态地址"),
                                    ),
                            )
                            .when(editor.dhcp, |this| {
                                this.child(
                                    div()
                                        .w_full()
                                        .rounded(px(8.))
                                        .bg(theme::surface_raised())
                                        .border_1()
                                        .border_color(theme::hairline_soft())
                                        .px(px(10.))
                                        .py(px(8.))
                                        .text_size(px(10.))
                                        .line_height(px(15.))
                                        .text_color(theme::text_muted())
                                        .child("由远端 DHCP/RA 获取地址、网关与 DNS；写入后等待接口 UP 且获得全局地址。"),
                                )
                            })
                            .when(!editor.dhcp, |this| {
                                this.child(
                                    v_flex()
                                        .w_full()
                                        .gap(px(8.))
                                        .child(
                                            v_flex()
                                                .w_full()
                                                .gap(px(4.))
                                                .child(network_editor_field_label("静态地址（CIDR，逗号分隔）"))
                                                .child(
                                                    Input::new(&editor.addresses_input)
                                                        .id("network-editor-addresses"),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .items_start()
                                                .gap(px(8.))
                                                .child(
                                                    v_flex()
                                                        .flex_1()
                                                        .gap(px(4.))
                                                        .child(network_editor_field_label("默认网关（可选）"))
                                                        .child(
                                                            Input::new(&editor.gateway_input)
                                                                .id("network-editor-gateway"),
                                                        ),
                                                )
                                                .child(
                                                    v_flex()
                                                        .flex_1()
                                                        .gap(px(4.))
                                                        .child(network_editor_field_label("DNS（可选）"))
                                                        .child(
                                                            Input::new(&editor.dns_input)
                                                                .id("network-editor-dns"),
                                                        ),
                                                ),
                                        ),
                                )
                            })
                            .when_some(editor.profile_input.as_ref(), |this, profile| {
                                this.child(
                                    v_flex()
                                        .w_full()
                                        .gap(px(4.))
                                        .child(network_editor_field_label(
                                            "NetworkManager 已有连接名称",
                                        ))
                                        .child(
                                            Input::new(profile).id("network-editor-profile"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(9.5))
                                                .text_color(theme::text_faint())
                                                .child("只修改已有连接；若名称不存在或设备不匹配，远端会拒绝执行。"),
                                        ),
                                )
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap(px(7.))
                                    .rounded(px(8.))
                                    .bg(theme::warning().opacity(0.08))
                                    .border_1()
                                    .border_color(theme::warning().opacity(0.25))
                                    .px(px(10.))
                                    .py(px(8.))
                                    .child(theme::icon(
                                        IconName::CircleAlert,
                                        13.,
                                        theme::warning(),
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_size(px(10.))
                                            .line_height(px(15.))
                                            .text_color(theme::text_muted())
                                            .child("应用需要远端 root 权限；若此接口承载当前 SSH 连接，网络可能立即中断。失败会即时回滚，SSH 失联时 90 秒看门狗会自动恢复原配置。"),
                                    ),
                            )
                            .when_some(editor.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .id("network-editor-error")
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
                                Button::new("network-editor-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_network_config_editor(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("network-editor-review")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.review_network_config(cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_semibold()
                                            .text_color(theme::accent_ink())
                                            .child("检查并确认"),
                                    ),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    pub(super) fn open_mount_editor(
        &mut self,
        node_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node_name) = self
            .system_state
            .as_ref()
            .filter(|state| state.node_id == node_id)
            .map(|state| state.node_name.clone())
        else {
            self.model.activity = "请先完成当前节点的系统盘点后再挂载文件系统".to_owned();
            cx.notify();
            return;
        };
        let source_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("/dev/sdb1、UUID=…、PARTUUID=… 或 LABEL=…")
        });
        let target_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("已存在的绝对挂载点，例如 /mnt/data")
        });
        let filesystem_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("可选，例如 ext4 / xfs；留空自动探测")
        });
        source_input.update(cx, |state, cx| state.focus(window, cx));
        self.network_config_editor = None;
        self.system_controls.timezone_editor = None;
        self.system_action = None;
        self.command_palette = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.forward_dialog = None;
        self.proxy_dialog = None;
        self.system_controls.mount_editor = Some(MountEditor {
            node_id,
            node_name,
            source_input,
            target_input,
            filesystem_input,
            error: None,
        });
        self.model.activity = "正在编辑受控挂载；确认前不会修改远端挂载表".to_owned();
        cx.notify();
    }

    fn close_mount_editor(&mut self, cx: &mut Context<Self>) {
        if self
            .system_action
            .as_ref()
            .is_some_and(|action| action.busy)
        {
            return;
        }
        self.system_controls.mount_editor = None;
        self.system_action = None;
        cx.notify();
    }

    fn review_mount_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.system_controls.mount_editor.as_ref() else {
            return;
        };
        let node_id = editor.node_id.clone();
        let source = editor.source_input.read(cx).value().trim().to_owned();
        let target = editor.target_input.read(cx).value().trim().to_owned();
        let filesystem = {
            let value = editor.filesystem_input.read(cx).value().trim().to_owned();
            (!value.is_empty()).then_some(value)
        };
        let operation = SystemOperation::MountFilesystem {
            source,
            target: target.clone(),
            filesystem,
        };
        if let Err(error) = operation.validate() {
            if let Some(editor) = self.system_controls.mount_editor.as_mut() {
                editor.error = Some(error.to_string());
            }
            cx.notify();
            return;
        }
        let normalized_target = target.trim_end_matches('/');
        let already_mounted = self
            .system_state
            .as_ref()
            .and_then(|state| state.inventory.as_ref())
            .is_some_and(|inventory| {
                inventory
                    .mounts
                    .iter()
                    .any(|mount| mount.target.trim_end_matches('/') == normalized_target)
            });
        if already_mounted {
            if let Some(editor) = self.system_controls.mount_editor.as_mut() {
                editor.error = Some("目标挂载点已挂载；请先卸载或选择其他目录".to_owned());
            }
            cx.notify();
            return;
        }
        if let Some(editor) = self.system_controls.mount_editor.as_mut() {
            editor.error = None;
        }
        self.request_system_action(node_id, operation, cx);
    }

    pub(super) fn open_timezone_editor(
        &mut self,
        node_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((node_name, current_timezone)) = self
            .system_state
            .as_ref()
            .filter(|state| state.node_id == node_id)
            .map(|state| {
                (
                    state.node_name.clone(),
                    state
                        .inventory
                        .as_ref()
                        .and_then(|inventory| inventory.timezone.clone()),
                )
            })
        else {
            self.model.activity = "请先完成当前节点的系统盘点后再修改时区".to_owned();
            cx.notify();
            return;
        };
        let timezone_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("IANA 时区，例如 Asia/Shanghai"));
        if let Some(timezone) = current_timezone.clone() {
            timezone_input.update(cx, |state, cx| state.set_value(timezone, window, cx));
        }
        timezone_input.update(cx, |state, cx| state.focus(window, cx));
        self.network_config_editor = None;
        self.system_controls.mount_editor = None;
        self.system_action = None;
        self.command_palette = None;
        self.node_editor = None;
        self.delete_confirm = None;
        self.forward_dialog = None;
        self.proxy_dialog = None;
        self.system_controls.timezone_editor = Some(TimezoneEditor {
            node_id,
            node_name,
            current_timezone,
            timezone_input,
            error: None,
        });
        self.model.activity = "正在编辑系统时区；确认前不会修改远端时间配置".to_owned();
        cx.notify();
    }

    fn close_timezone_editor(&mut self, cx: &mut Context<Self>) {
        if self
            .system_action
            .as_ref()
            .is_some_and(|action| action.busy)
        {
            return;
        }
        self.system_controls.timezone_editor = None;
        self.system_action = None;
        cx.notify();
    }

    fn review_timezone_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.system_controls.timezone_editor.as_ref() else {
            return;
        };
        let node_id = editor.node_id.clone();
        let timezone = editor.timezone_input.read(cx).value().trim().to_owned();
        let operation = SystemOperation::SetTimezone { timezone };
        if let Err(error) = operation.validate() {
            if let Some(editor) = self.system_controls.timezone_editor.as_mut() {
                editor.error = Some(error.to_string());
            }
            cx.notify();
            return;
        }
        if let Some(editor) = self.system_controls.timezone_editor.as_mut() {
            editor.error = None;
        }
        self.request_system_action(node_id, operation, cx);
    }

    pub(super) fn system_controls_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(editor) = self.system_controls.mount_editor.as_ref() {
            return self.mount_editor_overlay(editor, cx);
        }
        if let Some(editor) = self.system_controls.timezone_editor.as_ref() {
            return self.timezone_editor_overlay(editor, cx);
        }
        div().into_any_element()
    }

    fn mount_editor_overlay(&self, editor: &MountEditor, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("mount-editor-dialog")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(560.))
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
                                    .items_center()
                                    .gap(px(12.))
                                    .child(icon_tile(IconName::HardDrive, theme::warning(), 38.))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(15.))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child("受控挂载文件系统"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(theme::text_muted())
                                                    .child(editor.node_name.clone()),
                                            ),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(
                                        v_flex()
                                            .w_full()
                                            .gap(px(4.))
                                            .child(network_editor_field_label(
                                                "挂载源（设备、UUID、PARTUUID 或 LABEL）",
                                            ))
                                            .child(Input::new(&editor.source_input).id("mount-editor-source")),
                                    )
                                    .child(
                                        v_flex()
                                            .w_full()
                                            .gap(px(4.))
                                            .child(network_editor_field_label("挂载点（绝对路径，非系统关键目录）"))
                                            .child(Input::new(&editor.target_input).id("mount-editor-target")),
                                    )
                                    .child(
                                        v_flex()
                                            .w_full()
                                            .gap(px(4.))
                                            .child(network_editor_field_label("文件系统类型（可选）"))
                                            .child(Input::new(&editor.filesystem_input).id("mount-editor-filesystem")),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap(px(7.))
                                    .rounded(px(8.))
                                    .bg(theme::warning().opacity(0.08))
                                    .border_1()
                                    .border_color(theme::warning().opacity(0.25))
                                    .px(px(10.))
                                    .py(px(8.))
                                    .child(theme::icon(IconName::CircleAlert, 13., theme::warning()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_size(px(10.))
                                            .line_height(px(15.))
                                            .text_color(theme::text_muted())
                                            .child("挂载需要远端 root 权限；目标目录必须已存在且当前未挂载。挂载可能遮挡目标目录现有内容，确认后仍可能因设备或文件系统不匹配而失败。"),
                                    ),
                            )
                            .when_some(editor.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .id("mount-editor-error")
                                        .w_full()
                                        .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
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
                                Button::new("mount-editor-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_mount_editor(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("mount-editor-review")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.review_mount_editor(cx);
                                    }))
                                    .label("检查并确认"),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    fn timezone_editor_overlay(
        &self,
        editor: &TimezoneEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("timezone-editor-dialog")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::hex(0x05080CD8))
            .child(
                v_flex()
                    .w(px(510.))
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
                                    .items_center()
                                    .gap(px(12.))
                                    .child(icon_tile(IconName::Clock, theme::accent(), 38.))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .text_size(px(15.))
                                                    .font_semibold()
                                                    .text_color(theme::text_strong())
                                                    .child("设置系统时区"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(theme::text_muted())
                                                    .child(format!(
                                                        "{} · 当前 {}",
                                                        editor.node_name,
                                                        editor
                                                            .current_timezone
                                                            .as_deref()
                                                            .unwrap_or("未知")
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(4.))
                                    .child(network_editor_field_label("IANA 时区名称"))
                                    .child(Input::new(&editor.timezone_input).id("timezone-editor-input")),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .line_height(px(15.))
                                    .text_color(theme::text_muted())
                                    .child("使用 timedatectl 设置 IANA 时区（如 Asia/Shanghai、UTC）；仅修改时区，不改变 NTP 同步策略。需要远端 root 权限。"),
                            )
                            .when_some(editor.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .id("timezone-editor-error")
                                        .w_full()
                                        .child(notice_banner(theme::danger(), IconName::CircleAlert, error))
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
                                Button::new("timezone-editor-cancel")
                                    .ghost()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_timezone_editor(cx);
                                    }))
                                    .label("取消"),
                            )
                            .child(
                                Button::new("timezone-editor-review")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.review_timezone_editor(cx);
                                    }))
                                    .label("检查并确认"),
                            ),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    fn system_monitoring_panel(
        &self,
        snapshot: &orbit_runtime::SystemMonitorSnapshot,
        overview: &orbit_runtime::SystemMonitorOverview,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let samples = &snapshot.samples;
        let latest = samples.last();
        let cpu_values = samples
            .iter()
            .filter_map(|sample| sample.cpu_usage_percent.map(f32::from))
            .collect::<Vec<_>>();
        let memory_values = samples
            .iter()
            .filter_map(|sample| sample.memory_percent.map(f32::from))
            .collect::<Vec<_>>();
        let disk_values = samples
            .iter()
            .filter_map(|sample| sample.disk_percent.map(f32::from))
            .collect::<Vec<_>>();
        let network_values = samples
            .iter()
            .filter_map(|sample| {
                sample
                    .network_rx_rate
                    .zip(sample.network_tx_rate)
                    .map(|(rx, tx)| (rx.saturating_add(tx) as f32) / 1_048_576.0)
            })
            .collect::<Vec<_>>();
        let range_text = match (
            samples.first().map(|sample| sample.captured_at_unix),
            samples.last().map(|sample| sample.captured_at_unix),
        ) {
            (Some(first), Some(last)) => format!(
                "{} 次采样 · {}",
                samples.len(),
                format_monitor_window(first, last)
            ),
            _ => "等待首次采样".to_owned(),
        };
        let thresholds = snapshot.thresholds;
        let mut body = v_flex()
            .id("system-monitor-history")
            .w_full()
            .gap(px(9.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        h_flex()
                            .flex_1()
                            .flex_wrap()
                            .gap(px(5.))
                            .child(system_tag(IconName::Activity, &range_text, theme::accent()))
                            .child(system_tag(
                                IconName::Cpu,
                                &format!("阈值 CPU {}%", thresholds.cpu_percent),
                                theme::text_muted(),
                            ))
                            .child(system_tag(
                                IconName::MemoryStick,
                                &format!("内存 {}%", thresholds.memory_percent),
                                theme::text_muted(),
                            ))
                            .child(system_tag(
                                IconName::HardDrive,
                                &format!("磁盘 {}%", thresholds.disk_percent),
                                theme::text_muted(),
                            )),
                    )
                    .when(node_id.is_some(), |this| {
                        this.child(
                            Button::new("system-monitor-clear-history")
                                .ghost()
                                .h(px(26.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(node_id) = this
                                        .system_state
                                        .as_ref()
                                        .map(|state| state.node_id.clone())
                                    {
                                        this.clear_system_monitor_history(node_id, cx);
                                    }
                                }))
                                .label("清空当前历史"),
                        )
                    }),
            );
        if snapshot.alerts.is_empty() {
            body = body.child(
                h_flex()
                    .id("system-alert-empty")
                    .w_full()
                    .items_center()
                    .gap(px(6.))
                    .px(px(9.))
                    .py(px(7.))
                    .rounded(px(7.))
                    .bg(theme::success().opacity(0.07))
                    .border_1()
                    .border_color(theme::success().opacity(0.18))
                    .child(theme::icon(IconName::CircleCheck, 12., theme::success()))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::text_muted())
                            .child(if samples.is_empty() {
                                "尚无当前主机的监控历史"
                            } else {
                                "当前主机所有监控指标均低于告警阈值"
                            }),
                    )
                    .test_support(),
            );
        } else {
            body = body.child(
                v_flex()
                    .id("system-alert-list")
                    .w_full()
                    .gap(px(5.))
                    .children(snapshot.alerts.iter().enumerate().map(|(index, alert)| {
                        let tone = match alert.level {
                            orbit_runtime::SystemAlertLevel::Warning => theme::warning(),
                            orbit_runtime::SystemAlertLevel::Critical => theme::danger(),
                        };
                        h_flex()
                            .id(format!("system-alert-{index}"))
                            .w_full()
                            .items_center()
                            .gap(px(6.))
                            .px(px(9.))
                            .py(px(7.))
                            .rounded(px(7.))
                            .bg(tone.opacity(0.09))
                            .border_1()
                            .border_color(tone.opacity(0.25))
                            .child(theme::icon(IconName::CircleAlert, 12., tone))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(tone)
                                    .child(alert.message.clone()),
                            )
                            .test_support()
                            .into_any_element()
                    }))
                    .test_support(),
            );
        }
        body = body
            .child(
                h_flex()
                    .w_full()
                    .items_stretch()
                    .gap(px(9.))
                    .child(system_trend_card(
                        "system-trend-cpu",
                        "CPU 使用率",
                        latest
                            .and_then(|sample| sample.cpu_usage_percent)
                            .map(|value| format!("{value}%"))
                            .unwrap_or_else(|| "—".to_owned()),
                        "最近采样",
                        &cpu_values,
                        100.,
                        theme::blue(),
                    ))
                    .child(system_trend_card(
                        "system-trend-memory",
                        "内存使用率",
                        latest
                            .and_then(|sample| sample.memory_percent)
                            .map(|value| format!("{value}%"))
                            .unwrap_or_else(|| "—".to_owned()),
                        latest
                            .and_then(|sample| sample.memory_used)
                            .map(|used| format!("已用 {}", format_size(used)))
                            .unwrap_or_else(|| "未采集".to_owned())
                            .as_str(),
                        &memory_values,
                        100.,
                        theme::success(),
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_stretch()
                    .gap(px(9.))
                    .child(system_trend_card(
                        "system-trend-disk",
                        "系统盘使用率",
                        latest
                            .and_then(|sample| sample.disk_percent)
                            .map(|value| format!("{value}%"))
                            .unwrap_or_else(|| "—".to_owned()),
                        latest
                            .and_then(|sample| sample.disk_used)
                            .map(|used| format!("已用 {}", format_size(used)))
                            .unwrap_or_else(|| "未采集".to_owned())
                            .as_str(),
                        &disk_values,
                        100.,
                        theme::warning(),
                    ))
                    .child(system_trend_card(
                        "system-trend-network",
                        "网络吞吐",
                        latest
                            .and_then(|sample| sample.network_rx_rate.zip(sample.network_tx_rate))
                            .map(|(rx, tx)| {
                                format!("↓ {} · ↑ {}", format_rate(rx), format_rate(tx))
                            })
                            .unwrap_or_else(|| "—".to_owned()),
                        "接收 / 发送速率",
                        &network_values,
                        network_values.iter().copied().fold(1.0_f32, f32::max),
                        theme::violet(),
                    )),
            );
        let host_rows = if overview.hosts.is_empty() {
            vec![system_empty_line("尚无其他主机的监控快照")]
                .into_iter()
                .collect::<Vec<_>>()
        } else {
            overview
                .hosts
                .iter()
                .take(8)
                .enumerate()
                .map(|(index, host)| {
                    let is_current = node_id.is_some_and(|node_id| node_id == host.node_id);
                    let alert_tone = if host
                        .alerts
                        .iter()
                        .any(|alert| alert.level == orbit_runtime::SystemAlertLevel::Critical)
                    {
                        theme::danger()
                    } else if !host.alerts.is_empty() {
                        theme::warning()
                    } else {
                        theme::success()
                    };
                    h_flex()
                        .id(format!("system-monitor-host-{index}"))
                        .w_full()
                        .items_center()
                        .gap(px(7.))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(7.))
                        .bg(if is_current {
                            theme::accent().opacity(0.08)
                        } else {
                            theme::surface()
                        })
                        .border_1()
                        .border_color(if is_current {
                            theme::accent().opacity(0.35)
                        } else {
                            theme::hairline_soft()
                        })
                        .child(div().size(px(6.)).rounded(px(999.)).bg(alert_tone))
                        .child(
                            div()
                                .w(px(150.))
                                .flex_shrink_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(10.5))
                                .font_medium()
                                .text_color(theme::text_body())
                                .child(host.hostname.clone()),
                        )
                        .when(is_current, |this| {
                            this.child(system_tag(IconName::CircleCheck, "当前", theme::accent()))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .font_family("monospace")
                                .text_size(px(9.5))
                                .text_color(theme::text_muted())
                                .child(format!(
                                    "CPU {}% · MEM {}% · DISK {}% · {} 点",
                                    host.latest
                                        .cpu_usage_percent
                                        .map(|value| value.to_string())
                                        .unwrap_or_else(|| "—".to_owned()),
                                    host.latest
                                        .memory_percent
                                        .map(|value| value.to_string())
                                        .unwrap_or_else(|| "—".to_owned()),
                                    host.latest
                                        .disk_percent
                                        .map(|value| value.to_string())
                                        .unwrap_or_else(|| "—".to_owned()),
                                    host.sample_count,
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(format_monitor_age(host.sampled_at_unix)),
                        )
                        .when(!host.alerts.is_empty(), |this| {
                            this.child(system_tag(
                                IconName::CircleAlert,
                                &format!("{} 告警", host.alerts.len()),
                                alert_tone,
                            ))
                        })
                        .test_support()
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        };
        body = body.child(
            v_flex()
                .w_full()
                .gap(px(5.))
                .pt(px(2.))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(6.))
                        .child(theme::icon(IconName::Server, 12., theme::text_faint()))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_medium()
                                .text_color(theme::text_muted())
                                .child(format!(
                                    "多主机快照 · {} 台 · {} 条活动告警",
                                    overview.hosts.len(),
                                    overview.active_alert_count
                                )),
                        ),
                )
                .child(
                    v_flex()
                        .id("system-monitor-overview")
                        .w_full()
                        .gap(px(4.))
                        .children(host_rows)
                        .test_support(),
                ),
        );
        system_panel(
            IconName::Activity,
            "时序监控与告警",
            theme::success(),
            body.test_support().into_any_element(),
        )
    }

    fn clear_system_monitor_history(&mut self, node_id: String, cx: &mut Context<Self>) {
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        match runtime.system_monitor_clear_blocking(Some(&node_id)) {
            Ok(()) => {
                self.model.activity = "已清空当前主机的本地监控历史".to_owned();
            }
            Err(error) => {
                self.model.activity = format!("清空监控历史失败 ({}): {error}", error.code());
            }
        }
        cx.notify();
    }

    fn system_storage_panel(
        &self,
        inventory: &SystemInventory,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mount_body = if inventory.mounts.is_empty() {
            system_empty_line("未采集到挂载点信息")
        } else {
            v_flex()
                .id("system-mount-list")
                .w_full()
                .gap(px(6.))
                .children(inventory.mounts.iter().enumerate().map(|(index, mount)| {
                    let ratio = mount
                        .usage_percent
                        .map(|percent| f32::from(percent) / 100.)
                        .or_else(|| {
                            mount
                                .used
                                .zip(mount.size)
                                .and_then(|(used, size)| usage_percent(used, size))
                                .map(|percent| percent / 100.)
                        })
                        .unwrap_or(0.)
                        .clamp(0., 1.);
                    let tone = if ratio >= 0.9 {
                        theme::danger()
                    } else if ratio >= 0.75 {
                        theme::warning()
                    } else {
                        theme::success()
                    };
                    let fill_width = if ratio > 0. {
                        (160. * ratio).max(2.)
                    } else {
                        0.
                    };
                    let usage_text = match (mount.used, mount.size) {
                        (Some(used), Some(size)) => {
                            format!("{} / {}", format_size(used), format_size(size))
                        }
                        _ => "容量未知".to_owned(),
                    };
                    let percent_text = mount
                        .usage_percent
                        .map(|percent| format!("{percent}%"))
                        .unwrap_or_else(|| "—".to_owned());
                    let inode_text = mount
                        .inodes
                        .map(|inodes| match (mount.inodes_used, mount.inodes_percent) {
                            (Some(used), Some(percent)) => format!(
                                "inode {} / {} ({percent}%)",
                                compact_number(used),
                                compact_number(inodes)
                            ),
                            _ => format!("inode {}", compact_number(inodes)),
                        })
                        .unwrap_or_default();
                    let mount_point = mount.target.clone();
                    v_flex()
                        .id(format!("system-mount-{index}"))
                        .w_full()
                        .gap(px(4.))
                        .p(px(7.))
                        .rounded(px(7.))
                        .bg(theme::surface())
                        .border_1()
                        .border_color(theme::hairline_soft())
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family("monospace")
                                        .text_size(px(10.5))
                                        .text_color(theme::text_body())
                                        .child(mount.target.clone()),
                                )
                                .when(mount.read_only, |this| {
                                    this.child(system_tag(
                                        IconName::ShieldCheck,
                                        "只读",
                                        theme::warning(),
                                    ))
                                })
                                .child(
                                    div()
                                        .max_w(px(220.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_faint())
                                        .child(format!("{} · {}", mount.source, mount.fs_type)),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .w(px(160.))
                                        .h(px(4.))
                                        .rounded(px(2.))
                                        .bg(theme::surface_inset())
                                        .overflow_hidden()
                                        .child(div().w(px(fill_width)).h_full().bg(tone)),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(tone)
                                        .child(percent_text),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_muted())
                                        .child(usage_text),
                                )
                                .when(!inode_text.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(theme::text_faint())
                                            .child(inode_text),
                                    )
                                })
                                .child(div().flex_1())
                                .when_some(
                                    node_id
                                        .filter(|_| unmount_allowed(&mount_point))
                                        .map(str::to_owned),
                                    |this, node_id| {
                                        let operation = SystemOperation::UnmountFilesystem {
                                            target: mount_point.clone(),
                                        };
                                        this.child(
                                            Button::new(format!("system-mount-unmount-{index}"))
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
                                                        .text_color(theme::warning())
                                                        .child("卸载"),
                                                ),
                                        )
                                    },
                                ),
                        )
                        .into_any_element()
                }))
                .into_any_element()
        };
        let mut panel_body = v_flex()
            .w_full()
            .gap(px(8.))
            .child(mount_body)
            .when(
                !inventory.lvm_physical_volumes.is_empty()
                    || !inventory.lvm_volume_groups.is_empty()
                    || !inventory.lvm_logical_volumes.is_empty(),
                |this| this.child(self.system_lvm_rows(inventory, node_id, cx)),
            )
            .when(!inventory.luks_volumes.is_empty(), |this| {
                this.child(self.system_luks_rows(inventory, node_id, cx))
            });
        if let Some(node_id) = node_id.map(str::to_owned) {
            panel_body = panel_body.child(
                h_flex().w_full().justify_end().child(
                    Button::new("system-mount-open")
                        .outline()
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_mount_editor(node_id.clone(), window, cx);
                        }))
                        .label("挂载文件系统…"),
                ),
            );
        }
        system_panel(
            IconName::HardDrive,
            "存储与挂载点",
            theme::warning(),
            panel_body.into_any_element(),
        )
    }

    fn system_lvm_rows(
        &self,
        inventory: &SystemInventory,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let volume_group_summary = inventory
            .lvm_volume_groups
            .iter()
            .map(|group| {
                format!(
                    "{} · {} / 可用 {} · {} PV · {} LV",
                    group.name,
                    format_size(group.size),
                    format_size(group.free),
                    group.physical_volumes,
                    group.logical_volumes
                )
            })
            .collect::<Vec<_>>();
        let mut rows = vec![
            v_flex()
                .w_full()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(10.))
                        .font_medium()
                        .text_color(theme::text_muted())
                        .child(format!(
                            "LVM · {} PV · {} VG · {} LV",
                            inventory.lvm_physical_volumes.len(),
                            inventory.lvm_volume_groups.len(),
                            inventory.lvm_logical_volumes.len()
                        )),
                )
                .children(volume_group_summary.into_iter().take(8).map(|line| {
                    div()
                        .font_family("monospace")
                        .text_size(px(9.5))
                        .text_color(theme::text_faint())
                        .child(line)
                        .into_any_element()
                }))
                .into_any_element(),
        ];
        for (index, volume) in inventory.lvm_logical_volumes.iter().enumerate() {
            let active = volume.attributes.as_bytes().get(4) == Some(&b'a');
            let volume_group = volume.volume_group.clone();
            let logical_volume = volume.name.clone();
            let operation = if active {
                SystemOperation::DeactivateLvm {
                    volume_group,
                    logical_volume,
                }
            } else {
                SystemOperation::ActivateLvm {
                    volume_group,
                    logical_volume,
                }
            };
            rows.push(
                h_flex()
                    .id(format!("system-lvm-volume-{index}"))
                    .w_full()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(theme::surface())
                    .child(div().size(px(6.)).rounded(px(999.)).bg(if active {
                        theme::success()
                    } else {
                        theme::text_faint()
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family("monospace")
                            .text_size(px(10.))
                            .text_color(theme::text_body())
                            .child(format!(
                                "{}/{} · {}",
                                volume.volume_group,
                                volume.name,
                                format_size(volume.size)
                            )),
                    )
                    .child(system_tag(
                        if active {
                            IconName::CircleCheck
                        } else {
                            IconName::Circle
                        },
                        if active { "已激活" } else { "未激活" },
                        if active {
                            theme::success()
                        } else {
                            theme::text_faint()
                        },
                    ))
                    .when_some(node_id.map(str::to_owned), |this, node_id| {
                        let operation = operation.clone();
                        this.child(
                            Button::new(format!("system-lvm-toggle-{index}"))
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
                                .label(if active { "停用" } else { "激活" }),
                        )
                    })
                    .test_support()
                    .into_any_element(),
            );
        }
        v_flex()
            .id("system-lvm")
            .w_full()
            .gap(px(4.))
            .pt(px(4.))
            .border_t_1()
            .border_color(theme::hairline_soft())
            .children(rows)
            .test_support()
            .into_any_element()
    }

    fn system_luks_rows(
        &self,
        inventory: &SystemInventory,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .id("system-luks")
            .w_full()
            .gap(px(4.))
            .pt(px(4.))
            .border_t_1()
            .border_color(theme::hairline_soft())
            .child(
                div()
                    .text_size(px(10.))
                    .font_medium()
                    .text_color(theme::text_muted())
                    .child("LUKS 加密卷"),
            )
            .children(
                inventory
                    .luks_volumes
                    .iter()
                    .enumerate()
                    .map(|(index, volume)| {
                        let mapping = volume.kind == "crypt";
                        let operation = SystemOperation::CloseLuks {
                            name: volume.name.clone(),
                        };
                        h_flex()
                            .id(format!("system-luks-volume-{index}"))
                            .w_full()
                            .items_center()
                            .gap(px(6.))
                            .px(px(6.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(theme::surface())
                            .child(system_tag(
                                IconName::Lock,
                                if mapping { "已映射" } else { "未解锁" },
                                if mapping {
                                    theme::warning()
                                } else {
                                    theme::text_faint()
                                },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family("monospace")
                                    .text_size(px(10.))
                                    .text_color(theme::text_body())
                                    .child(format!(
                                        "{} · {} · {}",
                                        volume.name,
                                        if volume.filesystem.is_empty() {
                                            volume.kind.as_str()
                                        } else {
                                            volume.filesystem.as_str()
                                        },
                                        format_size(volume.size)
                                    )),
                            )
                            .when(mapping, |this| {
                                this.when_some(node_id.map(str::to_owned), |this, node_id| {
                                    let operation = operation.clone();
                                    this.child(
                                        Button::new(format!("system-luks-close-{index}"))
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
                                            .label("关闭"),
                                    )
                                })
                            })
                            .test_support()
                            .into_any_element()
                    }),
            )
            .test_support()
            .into_any_element()
    }

    fn system_swap_panel(
        &self,
        inventory: &SystemInventory,
        summary: Vec<String>,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = if inventory.swap_devices.is_empty() {
            system_line_rows(summary, "未采集到 Swap 信息", theme::text_body())
        } else {
            v_flex()
                .id("system-swap-list")
                .w_full()
                .gap(px(5.))
                .children(
                    inventory
                        .swap_devices
                        .iter()
                        .enumerate()
                        .map(|(index, device)| {
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family("monospace")
                                        .text_size(px(10.))
                                        .text_color(theme::text_body())
                                        .child(device.path.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(theme::text_muted())
                                        .child(format!(
                                            "{} · {} / {}",
                                            device.kind,
                                            format_size(device.used),
                                            format_size(device.size)
                                        )),
                                )
                                .when_some(node_id.map(str::to_owned), |this, node_id| {
                                    let operation = SystemOperation::SwapOff {
                                        device: device.path.clone(),
                                    };
                                    this.child(
                                        Button::new(format!("system-swap-off-{index}"))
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
                                                    .child("关闭"),
                                            ),
                                    )
                                })
                                .into_any_element()
                        }),
                )
                .into_any_element()
        };
        system_panel(IconName::MemoryStick, "Swap", theme::text_body(), body)
    }

    fn system_service_panel(
        &self,
        inventory: &SystemInventory,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = if inventory.services.is_empty() {
            system_empty_line("未采集到 systemd 服务列表")
        } else {
            v_flex()
                .id("system-service-list")
                .w_full()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme::text_muted())
                        .child(format!("共 {} 个服务", inventory.services.len())),
                )
                .children(inventory.services.iter().map(|service| {
                    let active = service.active == "active";
                    let tone = match service.active.as_str() {
                        "active" => theme::success(),
                        "failed" => theme::danger(),
                        "activating" | "deactivating" | "reloading" => theme::warning(),
                        _ => theme::text_faint(),
                    };
                    let (primary_label, primary_id, primary_operation) = if active {
                        (
                            "重启",
                            format!("system-service-restart-{}", service.unit),
                            SystemOperation::RestartService {
                                unit: service.unit.clone(),
                            },
                        )
                    } else {
                        (
                            "启动",
                            format!("system-service-start-{}", service.unit),
                            SystemOperation::StartService {
                                unit: service.unit.clone(),
                            },
                        )
                    };
                    h_flex()
                        .id(format!("system-service-{}", service.unit))
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .max_w(px(210.))
                                .flex_shrink_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family("monospace")
                                .text_size(px(10.))
                                .text_color(theme::text_body())
                                .child(service.unit.clone()),
                        )
                        .child(
                            div()
                                .w(px(88.))
                                .flex_shrink_0()
                                .text_size(px(9.5))
                                .text_color(tone)
                                .child(format!("{} / {}", service.active, service.sub)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(9.5))
                                .text_color(theme::text_faint())
                                .child(service.description.clone()),
                        )
                        .when_some(node_id.map(str::to_owned), |this, node_id| {
                            let primary_node = node_id.clone();
                            this.child(
                                Button::new(primary_id)
                                    .outline()
                                    .h(px(24.))
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.request_system_action(
                                            primary_node.clone(),
                                            primary_operation.clone(),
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
                            .when(active, |this| {
                                let stop_node = node_id.clone();
                                let stop_operation = SystemOperation::StopService {
                                    unit: service.unit.clone(),
                                };
                                this.child(
                                    Button::new(format!("system-service-stop-{}", service.unit))
                                        .ghost()
                                        .h(px(24.))
                                        .px(px(7.))
                                        .rounded(px(5.))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.request_system_action(
                                                stop_node.clone(),
                                                stop_operation.clone(),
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
        };
        system_panel(IconName::Server, "systemd 服务", theme::accent(), body)
    }

    fn system_log_panel(&self, inventory: &SystemInventory, cx: &mut Context<Self>) -> AnyElement {
        let logs = self.filtered_system_logs(inventory, cx);
        let can_use_logs = !logs.is_empty();
        let copy_logs = logs.clone();
        let export_logs = logs.clone();
        let host = if inventory.hostname.trim().is_empty() {
            "system".to_owned()
        } else {
            inventory.hostname.clone()
        };
        let controls = h_flex()
            .w_full()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().min_w(px(0.)).when_some(
                self.system_log_filter_input.as_ref(),
                |this, input| {
                    this.child(
                        Input::new(input)
                            .id("system-log-filter")
                            .w_full()
                            .h(px(28.)),
                    )
                },
            ))
            .child(
                Button::new("system-log-copy")
                    .secondary()
                    .h(px(28.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .disabled(!can_use_logs)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_system_logs(&copy_logs, cx);
                    }))
                    .label("复制"),
            )
            .child(
                Button::new("system-log-export")
                    .secondary()
                    .h(px(28.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .disabled(!can_use_logs)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.export_system_logs(&export_logs, &host, window, cx);
                    }))
                    .label("导出"),
            );
        system_panel(
            IconName::ScrollText,
            "系统日志",
            theme::text_body(),
            v_flex()
                .w_full()
                .gap(px(7.))
                .child(controls)
                .child(system_log_rows(
                    &logs,
                    "未采集到系统日志（journalctl 与常见日志文件均不可用）",
                ))
                .into_any_element(),
        )
    }

    fn system_time_panel(
        &self,
        time_summary: &[String],
        inventory: &SystemInventory,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = inventory.ntp_synchronized.unwrap_or(false);
        let mut body = v_flex()
            .w_full()
            .gap(px(7.))
            .child(system_chip_rows(time_summary.to_vec(), "未采集到时间配置"));
        if let Some(node_id) = node_id {
            let ntp_node_id = node_id.to_owned();
            let timezone_node_id = node_id.to_owned();
            body = body.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Button::new("system-ntp-toggle")
                            .secondary()
                            .h(px(28.))
                            .px(px(9.))
                            .rounded(px(6.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_system_action(
                                    ntp_node_id.clone(),
                                    SystemOperation::SetNtp { enabled: !enabled },
                                    cx,
                                );
                            }))
                            .label(if enabled { "关闭 NTP" } else { "开启 NTP" }),
                    )
                    .child(
                        Button::new("system-timezone-open")
                            .outline()
                            .h(px(28.))
                            .px(px(9.))
                            .rounded(px(6.))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_timezone_editor(timezone_node_id.clone(), window, cx);
                            }))
                            .label("设置时区…"),
                    ),
            );
        }
        system_panel(
            IconName::Clock,
            "时间与 NTP",
            theme::text_body(),
            body.into_any_element(),
        )
    }

    fn system_process_panel(
        &self,
        processes: &[ProcessInfo],
        threads: &[orbit_runtime::ThreadInfo],
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self
            .system_process_filter_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let mut visible = processes
            .iter()
            .filter(|process| query.is_empty() || process.command.to_lowercase().contains(&query))
            .collect::<Vec<_>>();
        visible.sort_by(|left, right| {
            right
                .cpu
                .parse::<f32>()
                .unwrap_or(0.)
                .total_cmp(&left.cpu.parse::<f32>().unwrap_or(0.))
        });
        let rows = if visible.is_empty() {
            system_empty_line(if processes.is_empty() {
                "未采集到进程信息"
            } else {
                "没有匹配的进程"
            })
        } else {
            let node_id = node_id.map(str::to_owned);
            v_flex()
                .id("system-process-list")
                .w_full()
                .max_h(px(280.))
                .overflow_y_scroll()
                .gap(px(4.))
                .children(visible.into_iter().map(|process| {
                    let node_id = node_id.clone();
                    let pid = process.pid;
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(44.))
                                .flex_shrink_0()
                                .text_right()
                                .text_size(px(10.))
                                .text_color(theme::text_faint())
                                .child(pid.to_string()),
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
                                .w(px(50.))
                                .flex_shrink_0()
                                .text_right()
                                .text_size(px(10.))
                                .text_color(theme::text_muted())
                                .child(format!("{}%", process.cpu)),
                        )
                        .child(
                            div()
                                .w(px(50.))
                                .flex_shrink_0()
                                .text_right()
                                .text_size(px(10.))
                                .text_color(theme::text_faint())
                                .child(format!("{}%", process.memory)),
                        )
                        .when_some(node_id, |this, node_id| {
                            let term_node = node_id.clone();
                            let kill_node = node_id;
                            this.child(
                                Button::new(format!("process-term-{pid}"))
                                    .ghost()
                                    .h(px(24.))
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.request_system_action(
                                            term_node.clone(),
                                            SystemOperation::SignalProcess { pid, force: false },
                                            cx,
                                        );
                                    }))
                                    .label("终止"),
                            )
                            .child(
                                Button::new(format!("process-kill-{pid}"))
                                    .ghost()
                                    .h(px(24.))
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.request_system_action(
                                            kill_node.clone(),
                                            SystemOperation::SignalProcess { pid, force: true },
                                            cx,
                                        );
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme::danger())
                                            .child("强制"),
                                    ),
                            )
                        })
                        .into_any_element()
                }))
                .into_any_element()
        };
        system_panel(
            IconName::Activity,
            "进程",
            theme::text_body(),
            v_flex()
                .w_full()
                .gap(px(7.))
                .when_some(self.system_process_filter_input.as_ref(), |this, input| {
                    this.child(
                        Input::new(input)
                            .id("system-process-filter")
                            .w_full()
                            .h(px(28.)),
                    )
                })
                .child(rows)
                .when(!threads.is_empty(), |this| {
                    this.child(
                        v_flex()
                            .id("system-thread-list")
                            .w_full()
                            .gap(px(3.))
                            .pt(px(6.))
                            .border_t_1()
                            .border_color(theme::hairline_soft())
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_medium()
                                    .text_color(theme::text_muted())
                                    .child(format!(
                                        "线程 Top {} · 共采集 {} 条",
                                        threads.len().min(12),
                                        threads.len()
                                    )),
                            )
                            .children(threads.iter().take(12).map(|thread| {
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap(px(7.))
                                    .font_family("monospace")
                                    .text_size(px(9.5))
                                    .child(
                                        div()
                                            .w(px(58.))
                                            .flex_shrink_0()
                                            .text_color(theme::text_faint())
                                            .child(format!("TID {}", thread.tid)),
                                    )
                                    .child(
                                        div()
                                            .w(px(58.))
                                            .flex_shrink_0()
                                            .text_color(theme::text_faint())
                                            .child(format!("PID {}", thread.pid)),
                                    )
                                    .child(
                                        div()
                                            .w(px(46.))
                                            .flex_shrink_0()
                                            .text_color(theme::text_muted())
                                            .child(format!("{}%", thread.cpu)),
                                    )
                                    .child(
                                        div()
                                            .w(px(28.))
                                            .flex_shrink_0()
                                            .text_color(theme::text_faint())
                                            .child(thread.state.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_color(theme::text_body())
                                            .child(thread.command.clone()),
                                    )
                                    .into_any_element()
                            }))
                            .test_support(),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn filtered_system_logs(
        &self,
        inventory: &SystemInventory,
        cx: &App,
    ) -> Vec<String> {
        let query = self
            .system_log_filter_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        inventory
            .recent_logs
            .iter()
            .filter(|line| query.is_empty() || line.to_lowercase().contains(&query))
            .cloned()
            .collect()
    }

    pub(super) fn copy_system_logs(&mut self, logs: &[String], cx: &mut Context<Self>) {
        if logs.is_empty() {
            self.model.activity = "没有可复制的系统日志".to_owned();
            cx.notify();
            return;
        }
        let text = logs.join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.model.activity = format!("已复制 {} 行系统日志", logs.len());
        cx.notify();
    }

    fn export_system_logs(
        &mut self,
        logs: &[String],
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if logs.is_empty() {
            self.model.activity = "没有可导出的系统日志".to_owned();
            cx.notify();
            return;
        }
        let text = logs.join("\n");
        let directory = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let file_stem = super::logs::sanitize_log_file_stem(host);
        let suggested = format!("orbitdesk-{file_stem}-system.log");
        let receiver = cx.prompt_for_new_path(&directory, Some(suggested.as_str()));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let result = std::fs::write(&path, text.as_bytes());
            let _ = cx.update(|_window, app| {
                let _ = this.update(app, |shell, cx| {
                    shell.model.activity = match result {
                        Ok(()) => format!("系统日志已导出到 {}", path.display()),
                        Err(error) => format!("系统日志导出失败：{error}"),
                    };
                    cx.notify();
                });
            });
        })
        .detach();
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

    fn capture_compose_snapshot(
        &mut self,
        node_id: Option<String>,
        project: String,
        project_status: String,
        config_files: String,
        cx: &mut Context<Self>,
    ) {
        if self.system_controls.compose.busy_project.is_some() {
            return;
        }
        if node_id.is_none() {
            let mut snapshots = self
                .system_controls
                .compose
                .preview_snapshots
                .iter()
                .filter(|snapshot| snapshot.project == project)
                .cloned()
                .collect::<Vec<_>>();
            if snapshots.is_empty() {
                snapshots = preview_compose_snapshots(&project, &project_status, &config_files);
            }
            let captured_at_unix = preview_monitor_now();
            let id = next_preview_snapshot_id(&snapshots, captured_at_unix);
            let snapshot = preview_compose_snapshot(
                &project,
                &project_status,
                &config_files,
                id,
                captured_at_unix,
                orbit_runtime::ComposeSnapshotReason::Manual,
                snapshots.len() + 1,
            );
            snapshots.push(snapshot);
            snapshots.sort_by(|left, right| {
                right
                    .captured_at_unix
                    .cmp(&left.captured_at_unix)
                    .then_with(|| right.id.cmp(&left.id))
            });
            snapshots.truncate(12);
            self.system_controls
                .compose
                .preview_snapshots
                .retain(|snapshot| snapshot.project != project);
            self.system_controls
                .compose
                .preview_snapshots
                .extend(snapshots);
            self.system_controls.compose.error = None;
            self.system_controls.compose.notice = Some((
                project.clone(),
                "预览模式：已在内存中保存模拟 Compose 快照".to_owned(),
            ));
            self.model.activity = format!("预览模式：已创建 {project} 的内存快照");
            cx.notify();
            return;
        }
        let node_id = node_id.expect("real node");
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let task_project = project.clone();
        let callback_node = node_id.clone();
        self.system_controls.compose.busy_project = Some(project.clone());
        self.system_controls.compose.error = None;
        self.system_controls.compose.notice = None;
        self.model.activity = format!("正在采集 Compose 项目 {project} 快照…");
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            runtime.system_compose_capture_snapshot_blocking(&node_id, &task_project, &config_files)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_compose_snapshot_capture(callback_node, project, result, cx);
            });
        })
        .detach();
    }

    fn finish_compose_snapshot_capture(
        &mut self,
        node_id: String,
        project: String,
        result: Result<orbit_runtime::ComposeSnapshotSummary, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        if !self
            .system_state
            .as_ref()
            .is_some_and(|state| state.node_id == node_id)
        {
            return;
        }
        self.system_controls.compose.busy_project = None;
        match result {
            Ok(snapshot) => {
                let message = format!(
                    "已保存 Compose 项目 {project} 快照 {}（{} 个服务）",
                    snapshot.id,
                    snapshot.services.len()
                );
                if self.system_controls.compose.node_id.is_empty() {
                    self.system_controls.compose.node_id = snapshot.machine_id.clone();
                }
                self.system_controls.compose.error = None;
                self.system_controls.compose.notice = Some((project, message.clone()));
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("Compose 快照采集失败 ({}): {error}", error.code());
                self.system_controls.compose.error = Some((project, message.clone()));
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    fn diff_compose_snapshot(
        &mut self,
        node_id: Option<String>,
        project: String,
        project_status: String,
        config_files: String,
        snapshot_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.system_controls.compose.busy_project.is_some() {
            return;
        }
        if node_id.is_none() {
            let mut snapshots = self
                .system_controls
                .compose
                .preview_snapshots
                .iter()
                .filter(|snapshot| snapshot.project == project)
                .cloned()
                .collect::<Vec<_>>();
            if snapshots.is_empty() {
                snapshots = preview_compose_snapshots(&project, &project_status, &config_files);
            }
            let Some(base) = snapshots
                .iter()
                .find(|snapshot| snapshot.id == snapshot_id)
                .cloned()
            else {
                return;
            };
            self.system_controls
                .compose
                .preview_snapshots
                .retain(|snapshot| snapshot.project != project);
            self.system_controls
                .compose
                .preview_snapshots
                .extend(snapshots);
            let current = preview_compose_snapshot(
                &project,
                &project_status,
                &config_files,
                "preview-current".to_owned(),
                preview_monitor_now(),
                orbit_runtime::ComposeSnapshotReason::Manual,
                9,
            );
            let diff = preview_compose_diff(&base, &current);
            self.system_controls.compose.diff = Some(diff);
            self.system_controls.compose.error = None;
            self.system_controls.compose.notice = None;
            self.model.activity = format!("预览模式：已比较 {project} 快照与当前模拟状态");
            cx.notify();
            return;
        }
        let node_id = node_id.expect("real node");
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        let task_project = project.clone();
        let callback_node = node_id.clone();
        self.system_controls.compose.busy_project = Some(project.clone());
        self.system_controls.compose.error = None;
        self.system_controls.compose.notice = None;
        self.model.activity = format!("正在比较 Compose 项目 {project} 当前状态…");
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            runtime.system_compose_diff_with_current_blocking(
                &node_id,
                &task_project,
                &config_files,
                &snapshot_id,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_compose_snapshot_diff(callback_node, project, result, cx);
            });
        })
        .detach();
    }

    fn finish_compose_snapshot_diff(
        &mut self,
        node_id: String,
        project: String,
        result: Result<orbit_runtime::ComposeSnapshotDiff, RuntimeError>,
        cx: &mut Context<Self>,
    ) {
        if !self
            .system_state
            .as_ref()
            .is_some_and(|state| state.node_id == node_id)
        {
            return;
        }
        self.system_controls.compose.busy_project = None;
        match result {
            Ok(diff) => {
                let message = if diff.has_changes() {
                    format!("已比较 Compose 项目 {project}：发现配置或服务变化")
                } else {
                    format!("Compose 项目 {project} 当前状态与快照一致")
                };
                self.system_controls.compose.diff = Some(diff);
                self.system_controls.compose.error = None;
                self.system_controls.compose.notice = Some((project, message.clone()));
                self.model.activity = message;
            }
            Err(error) => {
                let message = format!("Compose 差异计算失败 ({}): {error}", error.code());
                self.system_controls.compose.error = Some((project, message.clone()));
                self.model.activity = message;
            }
        }
        cx.notify();
    }

    fn restore_compose_snapshot(
        &mut self,
        node_id: Option<String>,
        project: String,
        config_files: String,
        snapshot_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.system_controls.compose.busy_project.is_some() {
            return;
        }
        self.request_system_action(
            node_id.unwrap_or_else(|| "preview".to_owned()),
            SystemOperation::RestoreComposeSnapshot {
                project,
                config_files,
                snapshot_id,
            },
            cx,
        );
    }

    fn system_compose_panel(
        &self,
        inventory: &SystemInventory,
        node_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = v_flex()
            .id("system-compose-list")
            .w_full()
            .gap(px(8.))
            .children(
                inventory
                    .compose_projects
                    .iter()
                    .enumerate()
                    .map(|(index, project)| {
                        let running = project.status.to_ascii_lowercase().contains("running");
                        let start = SystemOperation::StartCompose {
                            project: project.name.clone(),
                            config_files: project.config_files.clone(),
                        };
                        let stop = SystemOperation::StopCompose {
                            project: project.name.clone(),
                        };
                        let restart = SystemOperation::RestartCompose {
                            project: project.name.clone(),
                        };
                        let (snapshots, local_error) = if let Some(node_id) = node_id {
                            match self.open_runtime() {
                                Some(runtime) => match runtime
                                    .system_compose_snapshots_blocking(node_id, &project.name)
                                {
                                    Ok(snapshots) => (snapshots, None),
                                    Err(error) => (
                                        Vec::new(),
                                        Some(format!(
                                            "读取本地 Compose 快照失败 ({}): {error}",
                                            error.code()
                                        )),
                                    ),
                                },
                                None => (
                                    Vec::new(),
                                    Some("工作区未打开，无法读取本地 Compose 快照".to_owned()),
                                ),
                            }
                        } else {
                            let stored = self
                                .system_controls
                                .compose
                                .preview_snapshots
                                .iter()
                                .filter(|snapshot| snapshot.project == project.name)
                                .cloned()
                                .collect::<Vec<_>>();
                            let snapshots = if stored.is_empty() {
                                preview_compose_snapshots(
                                    &project.name,
                                    &project.status,
                                    &project.config_files,
                                )
                            } else {
                                stored
                            };
                            (snapshots, None)
                        };
                        let any_busy = self.system_controls.compose.busy_project.is_some();
                        let busy_match = self.system_controls.compose.busy_project.as_deref()
                            == Some(project.name.as_str());
                        let error = self
                            .system_controls
                            .compose
                            .error
                            .as_ref()
                            .filter(|(name, _)| name == &project.name)
                            .map(|(_, message)| message.clone())
                            .or(local_error);
                        let notice = self
                            .system_controls
                            .compose
                            .notice
                            .as_ref()
                            .filter(|(name, _)| name == &project.name)
                            .map(|(_, message)| message.clone());
                        let diff = self
                            .system_controls
                            .compose
                            .diff
                            .as_ref()
                            .filter(|diff| diff.project == project.name)
                            .cloned();
                        let header = h_flex()
                            .id(format!("system-compose-project-{index}"))
                            .w_full()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(theme::text_body())
                                    .child(project.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family("monospace")
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(project.config_files.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.))
                                    .text_color(if running {
                                        theme::success()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .child(project.status.clone()),
                            )
                            .when_some(node_id.map(str::to_owned), |this, node_id| {
                                let start_node = node_id.clone();
                                let restart_node = node_id.clone();
                                let stop_node = node_id;
                                let start_operation = start.clone();
                                let restart_operation = restart.clone();
                                let stop_operation = stop.clone();
                                this.when(!running, |this| {
                                    this.child(
                                        Button::new(format!("system-compose-start-{index}"))
                                            .outline()
                                            .h(px(24.))
                                            .px(px(7.))
                                            .rounded(px(5.))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.request_system_action(
                                                    start_node.clone(),
                                                    start_operation.clone(),
                                                    cx,
                                                );
                                            }))
                                            .label("启动"),
                                    )
                                })
                                .when(running, |this| {
                                    this.child(
                                        Button::new(format!("system-compose-restart-{index}"))
                                            .outline()
                                            .h(px(24.))
                                            .px(px(7.))
                                            .rounded(px(5.))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.request_system_action(
                                                    restart_node.clone(),
                                                    restart_operation.clone(),
                                                    cx,
                                                );
                                            }))
                                            .label("重启"),
                                    )
                                    .child(
                                        Button::new(format!("system-compose-stop-{index}"))
                                            .ghost()
                                            .h(px(24.))
                                            .px(px(7.))
                                            .rounded(px(5.))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.request_system_action(
                                                    stop_node.clone(),
                                                    stop_operation.clone(),
                                                    cx,
                                                );
                                            }))
                                            .label("停止"),
                                    )
                                })
                            });
                        let capture_node = node_id.map(str::to_owned);
                        let capture_project = project.name.clone();
                        let capture_status = project.status.clone();
                        let capture_files = project.config_files.clone();
                        let capture_button =
                            Button::new(format!("system-compose-snapshot-{index}"))
                                .outline()
                                .h(px(24.))
                                .px(px(7.))
                                .rounded(px(5.))
                                .disabled(any_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.capture_compose_snapshot(
                                        capture_node.clone(),
                                        capture_project.clone(),
                                        capture_status.clone(),
                                        capture_files.clone(),
                                        cx,
                                    );
                                }))
                                .label(if busy_match {
                                    "采集中…"
                                } else {
                                    "保存快照"
                                });
                        let mut snapshot_list = v_flex()
                            .id(format!("system-compose-snapshots-{index}"))
                            .w_full()
                            .gap(px(4.))
                            .pl(px(8.))
                            .pt(px(4.))
                            .border_t_1()
                            .border_color(theme::hairline_soft());
                        if let Some(error) = error {
                            snapshot_list = snapshot_list.child(
                                div()
                                    .id(format!("system-compose-snapshot-error-{index}"))
                                    .w_full()
                                    .child(notice_banner(
                                        theme::danger(),
                                        IconName::CircleAlert,
                                        error,
                                    ))
                                    .test_support(),
                            );
                        }
                        if busy_match {
                            snapshot_list = snapshot_list.child(
                                div()
                                    .id(format!("system-compose-snapshot-busy-{index}"))
                                    .text_size(px(9.5))
                                    .text_color(theme::accent())
                                    .child("正在读取 Compose 配置与容器状态…")
                                    .test_support(),
                            );
                        }
                        if let Some(notice) = notice {
                            snapshot_list = snapshot_list.child(
                                div()
                                    .id(format!("system-compose-snapshot-notice-{index}"))
                                    .text_size(px(9.5))
                                    .text_color(theme::success())
                                    .child(notice)
                                    .test_support(),
                            );
                        }
                        if snapshots.is_empty() {
                            snapshot_list = snapshot_list.child(
                                div()
                                    .id(format!("system-compose-snapshot-empty-{index}"))
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child("尚无快照；保存当前配置与容器状态后可进行差异比较或回滚")
                                    .test_support(),
                            );
                        } else {
                            let active_preview = self
                                .system_controls
                                .compose
                                .preview_active
                                .as_ref()
                                .filter(|(name, _)| name == &project.name)
                                .map(|(_, id)| id.clone());
                            snapshot_list =
                                snapshot_list.children(snapshots.iter().take(12).enumerate().map(
                                    |(snapshot_index, snapshot)| {
                                        let is_active =
                                            active_preview.as_deref() == Some(snapshot.id.as_str());
                                        let diff_node = node_id.map(str::to_owned);
                                        let diff_project = project.name.clone();
                                        let diff_status = project.status.clone();
                                        let diff_files = project.config_files.clone();
                                        let diff_snapshot = snapshot.id.clone();
                                        let restore_node = node_id.map(str::to_owned);
                                        let restore_project = project.name.clone();
                                        let restore_files = project.config_files.clone();
                                        let restore_snapshot = snapshot.id.clone();
                                        let reason = match snapshot.reason {
                                            orbit_runtime::ComposeSnapshotReason::Manual => "手动",
                                            orbit_runtime::ComposeSnapshotReason::PreRestore => {
                                                "回滚前"
                                            }
                                        };
                                        h_flex()
                                        .id(format!(
                                            "system-compose-snapshot-row-{index}-{snapshot_index}"
                                        ))
                                        .w_full()
                                        .items_center()
                                        .gap(px(6.))
                                        .rounded(px(6.))
                                        .px(px(7.))
                                        .py(px(5.))
                                        .bg(if is_active {
                                            theme::success().opacity(0.09)
                                        } else {
                                            theme::surface()
                                        })
                                        .border_1()
                                        .border_color(theme::hairline_soft())
                                        .child(system_tag(
                                            IconName::Container,
                                            reason,
                                            if snapshot.reason
                                                == orbit_runtime::ComposeSnapshotReason::PreRestore
                                            {
                                                theme::warning()
                                            } else {
                                                theme::accent()
                                            },
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(9.5))
                                                .text_color(theme::text_body())
                                                .child(format!(
                                                    "{} · {} 个文件 · {} 个服务 · {}",
                                                    format_monitor_age(snapshot.captured_at_unix),
                                                    snapshot.config_files.len(),
                                                    snapshot.services.len(),
                                                    snapshot.project_status
                                                )),
                                        )
                                        .when(is_active, |this| {
                                            this.child(system_tag(
                                                IconName::CircleCheck,
                                                "当前模拟点",
                                                theme::success(),
                                            ))
                                        })
                                        .child(
                                            Button::new(format!(
                                                "system-compose-diff-{index}-{snapshot_index}"
                                            ))
                                            .outline()
                                            .h(px(24.))
                                            .px(px(7.))
                                            .rounded(px(5.))
                                            .disabled(any_busy)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.diff_compose_snapshot(
                                                    diff_node.clone(),
                                                    diff_project.clone(),
                                                    diff_status.clone(),
                                                    diff_files.clone(),
                                                    diff_snapshot.clone(),
                                                    cx,
                                                );
                                            }))
                                            .label("差异"),
                                        )
                                        .child(
                                            Button::new(format!(
                                                "system-compose-restore-{index}-{snapshot_index}"
                                            ))
                                            .outline()
                                            .h(px(24.))
                                            .px(px(7.))
                                            .rounded(px(5.))
                                            .disabled(any_busy)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.restore_compose_snapshot(
                                                    restore_node.clone(),
                                                    restore_project.clone(),
                                                    restore_files.clone(),
                                                    restore_snapshot.clone(),
                                                    cx,
                                                );
                                            }))
                                            .label("回滚"),
                                        )
                                        .test_support()
                                        .into_any_element()
                                    },
                                ));
                        }
                        if let Some(diff) = diff {
                            snapshot_list = snapshot_list.child(compose_snapshot_diff_panel(diff));
                        }
                        v_flex()
                            .id(format!("system-compose-project-card-{index}"))
                            .w_full()
                            .gap(px(5.))
                            .rounded(px(8.))
                            .bg(theme::surface_raised())
                            .border_1()
                            .border_color(theme::hairline_soft())
                            .px(px(9.))
                            .py(px(8.))
                            .child(header.child(capture_button))
                            .child(snapshot_list.test_support())
                            .test_support()
                            .into_any_element()
                    }),
            )
            .test_support()
            .into_any_element();
        system_panel(IconName::Container, "Docker Compose", theme::accent(), body)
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
        let Some(action) = self.system_action.as_ref() else {
            return;
        };
        if action.busy {
            return;
        }
        let node_id = action.node_id.clone();
        let operation = action.operation.clone();
        if !self.is_runtime_open() {
            if matches!(&self.binding, RuntimeBinding::Demo)
                && let SystemOperation::RestoreComposeSnapshot {
                    project,
                    snapshot_id,
                    ..
                } = &operation
            {
                let selected_at = self
                    .system_controls
                    .compose
                    .preview_snapshots
                    .iter()
                    .find(|snapshot| snapshot.project == *project && snapshot.id == *snapshot_id)
                    .map(|snapshot| snapshot.captured_at_unix);
                if let Some(selected_at) = selected_at {
                    self.system_controls
                        .compose
                        .preview_snapshots
                        .retain(|snapshot| {
                            snapshot.project != *project || snapshot.captured_at_unix <= selected_at
                        });
                }
                self.system_controls.compose.preview_active =
                    Some((project.clone(), snapshot_id.clone()));
                self.system_controls.compose.notice = Some((
                    project.clone(),
                    format!("预览模式：已模拟回滚到快照 {snapshot_id}"),
                ));
                self.model.activity =
                    format!("预览模式：Compose 项目 {project} 已模拟回滚到 {snapshot_id}");
                self.system_action = None;
                cx.notify();
            }
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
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
        let was_network = self.system_action.as_ref().is_some_and(|action| {
            matches!(action.operation, SystemOperation::ApplyNetworkConfig(_))
        });
        let was_mount = self.system_action.as_ref().is_some_and(|action| {
            matches!(action.operation, SystemOperation::MountFilesystem { .. })
        });
        let was_timezone = self
            .system_action
            .as_ref()
            .is_some_and(|action| matches!(action.operation, SystemOperation::SetTimezone { .. }));
        let compose_project =
            self.system_action
                .as_ref()
                .and_then(|action| match &action.operation {
                    SystemOperation::RestoreComposeSnapshot { project, .. } => {
                        Some(project.clone())
                    }
                    _ => None,
                });
        let Some(action) = self.system_action.as_mut() else {
            return;
        };
        action.busy = false;
        match result {
            Ok(message) => {
                let node_id = action.node_id.clone();
                self.system_action = None;
                if was_network {
                    self.network_config_editor = None;
                }
                if was_mount {
                    self.system_controls.mount_editor = None;
                }
                if was_timezone {
                    self.system_controls.timezone_editor = None;
                }
                if let Some(project) = compose_project {
                    self.system_controls.compose.diff = None;
                    self.system_controls.compose.error = None;
                    self.system_controls.compose.notice = Some((project, message.clone()));
                }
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
                | SystemOperation::UnmountFilesystem { .. }
                | SystemOperation::SwapOff { .. }
                | SystemOperation::MountFilesystem { .. }
                | SystemOperation::ActivateLvm { .. }
                | SystemOperation::DeactivateLvm { .. }
                | SystemOperation::CloseLuks { .. }
                | SystemOperation::StopCompose { .. }
                | SystemOperation::RestartCompose { .. }
                | SystemOperation::SetTimezone { .. }
                | SystemOperation::ApplyNetworkConfig(_)
                | SystemOperation::RestoreComposeSnapshot { .. }
        );
        let network_summary = match &action.operation {
            SystemOperation::ApplyNetworkConfig(plan) => {
                Some(format_network_apply_plan_summary(plan))
            }
            _ => None,
        };
        let compose_summary = match &action.operation {
            SystemOperation::RestoreComposeSnapshot {
                project,
                config_files,
                snapshot_id,
            } => Some(format!(
                "{project} → {snapshot_id} · {} 个配置文件",
                config_files
                    .split(',')
                    .filter(|file| !file.trim().is_empty())
                    .count()
            )),
            _ => None,
        };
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
                                            .child(if network_summary.is_some() {
                                                "确认应用网络配置"
                                            } else if compose_summary.is_some() {
                                                "确认回滚 Compose 快照"
                                            } else {
                                                "确认系统操作"
                                            }),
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
                            .when_some(network_summary.clone(), |this, summary| {
                                this.child(
                                    v_flex()
                                        .id("system-action-network-warning")
                                        .w_full()
                                        .gap(px(5.))
                                        .rounded(px(8.))
                                        .bg(theme::danger().opacity(0.08))
                                        .border_1()
                                        .border_color(theme::danger().opacity(0.28))
                                        .px(px(10.))
                                        .py(px(9.))
                                        .child(
                                            div()
                                                .font_family(
                                                    cx.theme().mono_font_family.clone(),
                                                )
                                                .text_size(px(10.5))
                                                .text_color(theme::text_body())
                                                .child(summary),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .line_height(px(15.))
                                                .text_color(theme::danger())
                                                .child("断链风险：若目标接口承载当前 SSH 会话，确认后连接将立即中断。远端会先保存 0700 快照，验证失败即时回滚；若失联，90 秒看门狗将恢复原配置。"),
                                        )
                                        .test_support(),
                                )
                            })
                            .when_some(compose_summary.clone(), |this, summary| {
                                this.child(
                                    v_flex()
                                        .id("system-action-compose-warning")
                                        .w_full()
                                        .gap(px(5.))
                                        .rounded(px(8.))
                                        .bg(theme::danger().opacity(0.08))
                                        .border_1()
                                        .border_color(theme::danger().opacity(0.28))
                                        .px(px(10.))
                                        .py(px(9.))
                                        .child(
                                            div()
                                                .font_family(
                                                    cx.theme().mono_font_family.clone(),
                                                )
                                                .text_size(px(10.5))
                                                .text_color(theme::text_body())
                                                .child(summary),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .line_height(px(15.))
                                                .text_color(theme::danger())
                                                .child("回滚风险：将覆盖当前 Compose 配置文件，并重建、停止或移除不匹配的容器。执行前会自动保存回滚前快照；验证失败会尝试恢复当前配置与容器状态，若 SSH 连接中断或自动恢复失败，请使用保留的回滚前快照手动恢复。"),
                                        )
                                        .test_support(),
                                )
                            })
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
                                            } else if network_summary.is_some() {
                                                "确认应用并承担断链风险"
                                            } else if compose_summary.is_some() {
                                                "确认回滚并重建 Compose"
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

fn preview_monitor_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

fn network_apply_backend(
    interface: &orbit_runtime::NetworkInterfaceConfig,
) -> Option<orbit_runtime::NetworkConfigBackend> {
    match interface.backend.as_deref() {
        Some("NetworkManager")
            if interface
                .profile
                .as_deref()
                .is_some_and(|value| !value.is_empty()) =>
        {
            Some(orbit_runtime::NetworkConfigBackend::NetworkManager)
        }
        Some("netplan")
            if interface.config_file.as_deref().is_none_or(|file| {
                file == format!("/etc/netplan/90-orbitdesk-{}.yaml", interface.name)
            }) =>
        {
            Some(orbit_runtime::NetworkConfigBackend::Netplan)
        }
        Some("systemd-networkd")
            if interface.config_file.as_deref().is_none_or(|file| {
                file == format!(
                    "/etc/systemd/network/10-orbitdesk-{}.network",
                    interface.name
                )
            }) =>
        {
            Some(orbit_runtime::NetworkConfigBackend::SystemdNetworkd)
        }
        _ => None,
    }
}

fn split_network_editor_values(value: &str) -> Vec<String> {
    value
        .split([',', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

fn network_editor_field_label(label: &str) -> AnyElement {
    div()
        .text_size(px(10.))
        .font_medium()
        .text_color(theme::text_muted())
        .child(label.to_owned())
        .into_any_element()
}

fn format_network_apply_plan_summary(plan: &orbit_runtime::NetworkApplyPlan) -> String {
    let address = match &plan.address {
        orbit_runtime::NetworkAddressConfig::Dhcp => "DHCP / 自动获取".to_owned(),
        orbit_runtime::NetworkAddressConfig::Static {
            addresses,
            gateway,
            dns_servers,
        } => {
            let mut summary = addresses.join(", ");
            if let Some(gateway) = gateway {
                summary.push_str(&format!(" · 网关 {gateway}"));
            }
            if !dns_servers.is_empty() {
                summary.push_str(&format!(" · DNS {}", dns_servers.join(", ")));
            }
            summary
        }
    };
    let profile = plan
        .connection_name
        .as_ref()
        .map(|profile| format!(" · 连接 {profile}"))
        .unwrap_or_default();
    format!(
        "{} · {}{} → {}",
        plan.backend.label(),
        plan.interface,
        profile,
        address
    )
}

fn preview_hash(value: &str) -> String {
    fn fnv(value: &str, seed: u64) -> u64 {
        let mut hash = seed;
        for byte in value.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }
    format!(
        "{:016x}{:016x}{:016x}{:016x}",
        fnv(value, 0xcbf29ce484222325),
        fnv(value, 0x84222325cbf29ce4),
        fnv(value, 0x9e3779b97f4a7c15),
        fnv(value, 0x6a09e667f3bcc909)
    )
}

fn preview_compose_snapshot(
    project: &str,
    project_status: &str,
    config_files: &str,
    snapshot_id: String,
    captured_at_unix: u64,
    reason: orbit_runtime::ComposeSnapshotReason,
    version: usize,
) -> orbit_runtime::ComposeSnapshotSummary {
    let paths = config_files
        .split(',')
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .collect::<Vec<_>>();
    let config_files = paths
        .iter()
        .map(|path| {
            let size = 420 + version * 37 + path.len();
            orbit_runtime::ComposeSnapshotFileSummary {
                path: (*path).to_owned(),
                size,
                sha256: preview_hash(&format!("{project}:{path}:{version}")),
            }
        })
        .collect::<Vec<_>>();
    let gateway_image = if version >= 3 {
        "nginx:1.28"
    } else {
        "nginx:1.27"
    };
    let worker_running = version >= 2;
    let mut services = vec![
        orbit_runtime::ComposeServiceSnapshot {
            name: "gateway".to_owned(),
            declared: true,
            configured_image: Some(gateway_image.to_owned()),
            containers: vec![orbit_runtime::ComposeContainerSnapshot {
                name: format!("{project}-gateway-1"),
                service: "gateway".to_owned(),
                image: gateway_image.to_owned(),
                status: if version >= 3 {
                    "Up 4 seconds".to_owned()
                } else {
                    "Up 18 days".to_owned()
                },
                running: true,
            }],
        },
        orbit_runtime::ComposeServiceSnapshot {
            name: "worker".to_owned(),
            declared: true,
            configured_image: Some(if version >= 2 {
                "queue:1.5".to_owned()
            } else {
                "queue:1.4".to_owned()
            }),
            containers: vec![orbit_runtime::ComposeContainerSnapshot {
                name: format!("{project}-worker-1"),
                service: "worker".to_owned(),
                image: if version >= 2 {
                    "queue:1.5".to_owned()
                } else {
                    "queue:1.4".to_owned()
                },
                status: if worker_running {
                    "Up 2 minutes".to_owned()
                } else {
                    "Exited (0) 12 minutes ago".to_owned()
                },
                running: worker_running,
            }],
        },
    ];
    if version >= 9 {
        services.push(orbit_runtime::ComposeServiceSnapshot {
            name: "scheduler".to_owned(),
            declared: true,
            configured_image: Some("scheduler:2.0".to_owned()),
            containers: vec![orbit_runtime::ComposeContainerSnapshot {
                name: format!("{project}-scheduler-1"),
                service: "scheduler".to_owned(),
                image: "scheduler:2.0".to_owned(),
                status: "Up 1 second".to_owned(),
                running: true,
            }],
        });
    }
    let rendered_status = if project_status.trim().is_empty() {
        let running = services.iter().filter(|service| service.running()).count();
        if running > 0 {
            format!("running({running})")
        } else {
            "stopped".to_owned()
        }
    } else if version >= 9 {
        format!(
            "running({})",
            services.iter().filter(|service| service.running()).count()
        )
    } else {
        project_status.to_owned()
    };
    orbit_runtime::ComposeSnapshotSummary {
        id: snapshot_id,
        machine_id: "preview".to_owned(),
        project: project.to_owned(),
        captured_at_unix,
        reason,
        project_status: rendered_status,
        total_config_bytes: config_files.iter().map(|file| file.size).sum(),
        config_files,
        services,
    }
}

#[cfg(test)]
mod controls_ui_tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{App, ScrollDelta, TestAppContext, Window, point, px};
    use orbit_domain::{MachineInput, MachineStatus, MachineStatusReport, SecretString};
    use orbit_runtime::{NativeRuntime, RuntimePaths, SystemInventory};

    use super::super::{OrbitShell, SystemState};
    use crate::model::AppSection;

    fn click_in_system_detail(window: &mut Window, app: &mut App, id: &str) {
        let element_id = id.to_owned();
        for _ in 0..16 {
            let target = window
                .try_find(element_id.clone())
                .unwrap_or_else(|| panic!("missing system test anchor {id}"));
            if target.visible() {
                break;
            }
            let viewport = window
                .try_find("system-detail")
                .expect("system detail viewport")
                .bounds();
            let delta_y = viewport.center().y - target.bounds().center().y;
            window.scroll(
                "system-detail",
                ScrollDelta::Pixels(point(px(0.), delta_y)),
                app,
            );
            window.render_frame(app);
        }
        let target = window
            .try_find(element_id.clone())
            .unwrap_or_else(|| panic!("missing system test anchor {id}"));
        assert!(target.visible(), "{id} should be visible after scrolling");
        window.click(element_id, app);
        window.render_frame(app);
    }

    #[gpui_kit::test]
    fn compose_snapshot_preview_captures_diffs_and_confirms_restore(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, _| OrbitShell::new());
        cx.update(|window, app| {
            window.render_frame(app);
            window.click("nav-system", app);
            window.render_frame(app);
            assert!(window.try_find("system-preview").is_some());
            assert!(window.try_find("system-compose-snapshot-0").is_some());
            assert!(window.try_find("system-compose-snapshot-row-0-0").is_some());

            click_in_system_detail(window, app, "system-compose-snapshot-0");
            assert_eq!(
                view.read(app)
                    .system_controls
                    .compose
                    .preview_snapshots
                    .iter()
                    .filter(|snapshot| snapshot.project == "edge-stack")
                    .count(),
                3
            );
            assert!(
                window
                    .try_find("system-compose-snapshot-notice-0")
                    .is_some()
            );
            assert!(window.try_find("system-compose-snapshot-row-0-1").is_some());

            click_in_system_detail(window, app, "system-compose-diff-0-1");
            assert!(window.try_find("system-compose-diff-panel").is_some());
            assert!(window.try_find("system-compose-diff-file-0").is_some());
            assert!(window.try_find("system-compose-diff-service-0").is_some());
            assert!(window.try_find("system-compose-diff-status-0").is_some());
            let diff = view
                .read(app)
                .system_controls
                .compose
                .diff
                .clone()
                .expect("preview compose diff");
            assert!(diff.has_changes());
            assert!(!diff.services_added.is_empty());

            click_in_system_detail(window, app, "system-compose-restore-0-1");
            assert!(window.try_find("system-action-dialog").is_some());
            assert!(window.try_find("system-action-compose-warning").is_some());
            window.click("system-action-cancel", app);
            window.render_frame(app);
            assert!(view.read(app).system_action.is_none());
            assert!(window.try_find("system-compose-diff-panel").is_some());

            click_in_system_detail(window, app, "system-compose-restore-0-1");
            window.click("system-action-confirm", app);
            window.render_frame(app);
            assert!(view.read(app).system_action.is_none());
            assert_eq!(
                view.read(app).system_controls.compose.preview_active,
                Some(("edge-stack".to_owned(), "preview-edge-stack-2".to_owned()))
            );
            assert!(
                view.read(app)
                    .system_controls
                    .compose
                    .notice
                    .as_ref()
                    .is_some_and(|(_, message)| message.contains("模拟回滚"))
            );
        });
    }

    #[gpui_kit::test]
    fn mount_and_timezone_forms_validate_and_return_to_drafts_on_cancel(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let created = runtime
            .create_node_blocking(MachineInput {
                name: Some("Controls Node".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(22),
                user: Some("root".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("secret")),
                ..MachineInput::default()
            })
            .expect("create node");
        let node_id = created.id.to_string();
        runtime
            .record_status_blocking(
                &node_id,
                MachineStatusReport {
                    status: MachineStatus::Online,
                    checked_at: Some(1),
                    latency_ms: Some(5),
                    refresh_error: None,
                },
            )
            .expect("record online");
        let (view, cx) =
            cx.add_window_view(|window, cx| OrbitShell::from_runtime(runtime, window, cx));
        cx.update(|window, app| {
            view.update(app, |shell, cx| {
                shell.system_state = Some(SystemState {
                    node_id: node_id.clone(),
                    node_name: "Controls Node".to_owned(),
                    loading: false,
                    error: None,
                    inventory: Some(SystemInventory {
                        hostname: "controls-node".to_owned(),
                        timezone: Some("UTC".to_owned()),
                        ..SystemInventory::default()
                    }),
                });
                shell.model.select_section(AppSection::System);
                cx.notify();
            });
            window.render_frame(app);
            assert!(window.try_find("system-mount-open").is_some());
            assert!(window.try_find("system-timezone-open").is_some());

            click_in_system_detail(window, app, "system-mount-open");
            assert!(window.try_find("mount-editor-dialog").is_some());
            assert!(window.try_find("mount-editor-source").is_some());
            let mount = view
                .read(app)
                .system_controls
                .mount_editor
                .clone()
                .expect("mount editor");
            mount.source_input.update(app, |state, cx| {
                state.set_value("relative-device", window, cx)
            });
            window.click("mount-editor-review", app);
            window.render_frame(app);
            assert!(view.read(app).system_action.is_none());
            assert!(window.try_find("mount-editor-error").is_some());

            mount
                .source_input
                .update(app, |state, cx| state.set_value("/dev/sdb1", window, cx));
            mount
                .target_input
                .update(app, |state, cx| state.set_value("/mnt/backup", window, cx));
            mount
                .filesystem_input
                .update(app, |state, cx| state.set_value("ext4", window, cx));
            window.click("mount-editor-review", app);
            window.render_frame(app);
            assert!(window.try_find("system-action-dialog").is_some());
            match &view
                .read(app)
                .system_action
                .as_ref()
                .expect("mount action")
                .operation
            {
                orbit_runtime::SystemOperation::MountFilesystem {
                    source,
                    target,
                    filesystem,
                } => {
                    assert_eq!(source, "/dev/sdb1");
                    assert_eq!(target, "/mnt/backup");
                    assert_eq!(filesystem.as_deref(), Some("ext4"));
                }
                other => panic!("unexpected mount operation: {other:?}"),
            }
            window.click("system-action-cancel", app);
            window.render_frame(app);
            assert!(window.try_find("mount-editor-dialog").is_some());
            window.click("mount-editor-cancel", app);
            window.render_frame(app);
            assert!(view.read(app).system_controls.mount_editor.is_none());

            click_in_system_detail(window, app, "system-timezone-open");
            assert!(window.try_find("timezone-editor-dialog").is_some());
            let timezone = view
                .read(app)
                .system_controls
                .timezone_editor
                .clone()
                .expect("timezone editor");
            timezone.timezone_input.update(app, |state, cx| {
                state.set_value("../etc/passwd", window, cx)
            });
            window.click("timezone-editor-review", app);
            window.render_frame(app);
            assert!(view.read(app).system_action.is_none());
            assert!(window.try_find("timezone-editor-error").is_some());

            timezone.timezone_input.update(app, |state, cx| {
                state.set_value("Asia/Shanghai", window, cx)
            });
            window.click("timezone-editor-review", app);
            window.render_frame(app);
            assert!(window.try_find("system-action-dialog").is_some());
            assert_eq!(
                view.read(app)
                    .system_action
                    .as_ref()
                    .map(|action| action.operation.clone()),
                Some(orbit_runtime::SystemOperation::SetTimezone {
                    timezone: "Asia/Shanghai".to_owned()
                })
            );
            window.click("system-action-cancel", app);
            window.render_frame(app);
            assert!(window.try_find("timezone-editor-dialog").is_some());
            window.click("timezone-editor-cancel", app);
            window.render_frame(app);
            assert!(view.read(app).system_controls.timezone_editor.is_none());
        });
    }
}

fn preview_compose_snapshots(
    project: &str,
    project_status: &str,
    config_files: &str,
) -> Vec<orbit_runtime::ComposeSnapshotSummary> {
    let now = preview_monitor_now();
    vec![
        preview_compose_snapshot(
            project,
            project_status,
            config_files,
            format!("preview-{}-2", project),
            now.saturating_sub(90),
            orbit_runtime::ComposeSnapshotReason::Manual,
            2,
        ),
        preview_compose_snapshot(
            project,
            project_status,
            config_files,
            format!("preview-{}-1", project),
            now.saturating_sub(420),
            orbit_runtime::ComposeSnapshotReason::Manual,
            1,
        ),
    ]
}

fn next_preview_snapshot_id(
    snapshots: &[orbit_runtime::ComposeSnapshotSummary],
    captured_at_unix: u64,
) -> String {
    format!("preview-{captured_at_unix}-{}", snapshots.len() + 1)
}

fn preview_compose_diff(
    base: &orbit_runtime::ComposeSnapshotSummary,
    target: &orbit_runtime::ComposeSnapshotSummary,
) -> orbit_runtime::ComposeSnapshotDiff {
    let base_files = base
        .config_files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect::<std::collections::BTreeMap<_, _>>();
    let target_files = target
        .config_files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect::<std::collections::BTreeMap<_, _>>();
    let paths = base_files
        .keys()
        .chain(target_files.keys())
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    let mut config_changes = Vec::new();
    for path in paths {
        match (base_files.get(path), target_files.get(path)) {
            (None, Some(_)) => config_changes.push(orbit_runtime::ComposeConfigFileDiff {
                path: path.to_owned(),
                kind: orbit_runtime::ComposeFileChangeKind::Added,
                added_lines: 18,
                removed_lines: 0,
            }),
            (Some(_), None) => config_changes.push(orbit_runtime::ComposeConfigFileDiff {
                path: path.to_owned(),
                kind: orbit_runtime::ComposeFileChangeKind::Removed,
                added_lines: 0,
                removed_lines: 14,
            }),
            (Some(before), Some(after)) if before.sha256 != after.sha256 => {
                config_changes.push(orbit_runtime::ComposeConfigFileDiff {
                    path: path.to_owned(),
                    kind: orbit_runtime::ComposeFileChangeKind::Modified,
                    added_lines: 7,
                    removed_lines: 3,
                })
            }
            _ => {}
        }
    }
    let base_services = base
        .services
        .iter()
        .map(|service| (service.name.as_str(), service))
        .collect::<std::collections::BTreeMap<_, _>>();
    let target_services = target
        .services
        .iter()
        .map(|service| (service.name.as_str(), service))
        .collect::<std::collections::BTreeMap<_, _>>();
    let names = base_services
        .keys()
        .chain(target_services.keys())
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    let mut services_added = Vec::new();
    let mut services_removed = Vec::new();
    let mut service_changes = Vec::new();
    for name in names {
        match (base_services.get(name), target_services.get(name)) {
            (None, Some(_)) => services_added.push(name.to_owned()),
            (Some(_), None) => services_removed.push(name.to_owned()),
            (Some(before), Some(after)) => {
                let images_before = before.container_images();
                let images_after = after.container_images();
                let mut statuses_before = before.container_statuses();
                let mut statuses_after = after.container_statuses();
                statuses_before.sort();
                statuses_after.sort();
                if before.configured_image != after.configured_image
                    || images_before != images_after
                    || statuses_before != statuses_after
                    || before.running() != after.running()
                {
                    service_changes.push(orbit_runtime::ComposeServiceDiff {
                        service: name.to_owned(),
                        configured_image_before: before.configured_image.clone(),
                        configured_image_after: after.configured_image.clone(),
                        images_before,
                        images_after,
                        statuses_before,
                        statuses_after,
                        running_before: before.running(),
                        running_after: after.running(),
                    });
                }
            }
            (None, None) => {}
        }
    }
    orbit_runtime::ComposeSnapshotDiff {
        project: base.project.clone(),
        base_snapshot_id: base.id.clone(),
        target_snapshot_id: None,
        base_captured_at_unix: base.captured_at_unix,
        target_captured_at_unix: target.captured_at_unix,
        config_changes,
        services_added,
        services_removed,
        service_changes,
    }
}

fn format_compose_diff_statuses(statuses: &[String]) -> String {
    if statuses.is_empty() {
        "无容器".to_owned()
    } else {
        statuses.join(" | ")
    }
}

fn compose_snapshot_diff_panel(diff: orbit_runtime::ComposeSnapshotDiff) -> AnyElement {
    let mut body = v_flex()
        .id("system-compose-diff-panel")
        .w_full()
        .gap(px(5.))
        .rounded(px(7.))
        .bg(theme::surface_raised())
        .border_1()
        .border_color(theme::accent().opacity(0.25))
        .px(px(8.))
        .py(px(7.))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(6.))
                .child(theme::icon(IconName::FileText, 12., theme::accent()))
                .child(
                    div()
                        .text_size(px(10.))
                        .font_medium()
                        .text_color(theme::text_body())
                        .child(format!(
                            "快照 {} → 当前",
                            diff.base_snapshot_id.chars().take(24).collect::<String>()
                        )),
                )
                .child(div().flex_1())
                .child(system_tag(
                    IconName::Activity,
                    if diff.has_changes() {
                        "有差异"
                    } else {
                        "一致"
                    },
                    if diff.has_changes() {
                        theme::warning()
                    } else {
                        theme::success()
                    },
                )),
        );
    if !diff.has_changes() {
        return body
            .child(
                div()
                    .id("system-compose-diff-empty")
                    .text_size(px(9.5))
                    .text_color(theme::success())
                    .child("配置文件、声明服务、镜像与运行状态均与当前一致")
                    .test_support(),
            )
            .test_support()
            .into_any_element();
    }
    if !diff.config_changes.is_empty() {
        body =
            body.child(
                v_flex()
                    .w_full()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child(format!("配置文件变化 · {}", diff.config_changes.len())),
                    )
                    .children(diff.config_changes.iter().take(8).enumerate().map(
                        |(index, change)| {
                            let (label, tone) = match change.kind {
                                orbit_runtime::ComposeFileChangeKind::Added => {
                                    ("新增", theme::success())
                                }
                                orbit_runtime::ComposeFileChangeKind::Removed => {
                                    ("删除", theme::danger())
                                }
                                orbit_runtime::ComposeFileChangeKind::Modified => {
                                    ("修改", theme::warning())
                                }
                            };
                            h_flex()
                                .id(format!("system-compose-diff-file-{index}"))
                                .w_full()
                                .items_center()
                                .gap(px(6.))
                                .child(system_tag(IconName::FileText, label, tone))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family("monospace")
                                        .text_size(px(9.))
                                        .text_color(theme::text_body())
                                        .child(change.path.clone()),
                                )
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_size(px(9.))
                                        .text_color(theme::success())
                                        .child(format!("+{}", change.added_lines)),
                                )
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_size(px(9.))
                                        .text_color(theme::danger())
                                        .child(format!("-{}", change.removed_lines)),
                                )
                                .test_support()
                                .into_any_element()
                        },
                    )),
            );
    }
    if !diff.services_added.is_empty() || !diff.services_removed.is_empty() {
        let mut changes = Vec::new();
        if !diff.services_added.is_empty() {
            changes.push(format!("新增服务: {}", diff.services_added.join(", ")));
        }
        if !diff.services_removed.is_empty() {
            changes.push(format!("移除服务: {}", diff.services_removed.join(", ")));
        }
        body = body.child(
            div()
                .id("system-compose-diff-services")
                .w_full()
                .text_size(px(9.5))
                .text_color(theme::text_body())
                .child(changes.join(" · "))
                .test_support(),
        );
    }
    if !diff.service_changes.is_empty() {
        body = body.child(
            v_flex()
                .w_full()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(9.5))
                        .font_medium()
                        .text_color(theme::text_muted())
                        .child(format!(
                            "服务状态/镜像变化 · {}",
                            diff.service_changes.len()
                        )),
                )
                .children(diff.service_changes.iter().take(8).enumerate().map(
                    |(index, change)| {
                        let before_image = change
                            .configured_image_before
                            .clone()
                            .or_else(|| change.images_before.first().cloned())
                            .unwrap_or_else(|| "—".to_owned());
                        let after_image = change
                            .configured_image_after
                            .clone()
                            .or_else(|| change.images_after.first().cloned())
                            .unwrap_or_else(|| "—".to_owned());
                        let status_changed = change.statuses_before != change.statuses_after;
                        let status_before = format_compose_diff_statuses(&change.statuses_before);
                        let status_after = format_compose_diff_statuses(&change.statuses_after);
                        v_flex()
                            .id(format!("system-compose-diff-service-{index}"))
                            .w_full()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .w(px(110.))
                                            .text_size(px(9.5))
                                            .font_medium()
                                            .text_color(theme::text_body())
                                            .child(change.service.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .font_family("monospace")
                                            .text_size(px(9.))
                                            .text_color(theme::text_muted())
                                            .child(if before_image == after_image {
                                                after_image
                                            } else {
                                                format!("{before_image} → {after_image}")
                                            }),
                                    )
                                    .child(system_tag(
                                        IconName::Activity,
                                        if change.running_before == change.running_after {
                                            if change.running_after {
                                                "运行中"
                                            } else {
                                                "已停止"
                                            }
                                        } else if change.running_after {
                                            "停止 → 运行"
                                        } else {
                                            "运行 → 停止"
                                        },
                                        if change.running_before == change.running_after {
                                            theme::text_muted()
                                        } else {
                                            theme::warning()
                                        },
                                    )),
                            )
                            .when(status_changed, |this| {
                                this.child(
                                    h_flex()
                                        .id(format!("system-compose-diff-status-{index}"))
                                        .w_full()
                                        .items_center()
                                        .gap(px(5.))
                                        .pl(px(116.))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(8.5))
                                                .text_color(theme::warning())
                                                .child("状态变更"),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .font_family("monospace")
                                                .text_size(px(9.))
                                                .text_color(theme::warning())
                                                .child(format!("{status_before} → {status_after}")),
                                        )
                                        .test_support(),
                                )
                            })
                            .test_support()
                            .into_any_element()
                    },
                )),
        );
    }
    body.test_support().into_any_element()
}

fn preview_monitor_snapshot(inventory: &SystemInventory) -> orbit_runtime::SystemMonitorSnapshot {
    let now = inventory
        .captured_at_unix
        .filter(|value| *value > 0)
        .unwrap_or_else(preview_monitor_now);
    let memory_total = inventory.memory_total.or(Some(16 * 1024 * 1024 * 1024));
    let disk_total = inventory.disk_total.or(Some(128 * 1024 * 1024 * 1024));
    let samples = (0..36_u64)
        .map(|index| {
            let cpu = (32 + (index * 11 + index / 4) % 19) as u8;
            let memory = (43 + (index * 3 + index / 6) % 7) as u8;
            let disk = (46 + index / 9) as u8;
            let rx_rate = 1_800_000 + (index % 7) * 340_000;
            let tx_rate = 720_000 + (index % 5) * 210_000;
            orbit_runtime::SystemMetricSample {
                captured_at_unix: now.saturating_sub((35 - index) * 5),
                cpu_load_1m: Some(0.35 + (index % 9) as f32 * 0.04),
                cpu_usage_percent: Some(cpu),
                memory_used: memory_total.map(|total| total * u64::from(memory) / 100),
                memory_total,
                memory_percent: Some(memory),
                disk_used: disk_total.map(|total| total * u64::from(disk) / 100),
                disk_total,
                disk_percent: Some(disk),
                network_rx_bytes: Some(8_200_000_000 + index * rx_rate),
                network_tx_bytes: Some(3_400_000_000 + index * tx_rate),
                network_rx_rate: Some(rx_rate),
                network_tx_rate: Some(tx_rate),
                cpu_total_ticks: Some(22_000_000 + index * 1_000),
                cpu_idle_ticks: Some(17_500_000 + index * 650),
            }
        })
        .collect::<Vec<_>>();
    let thresholds = orbit_runtime::SystemAlertThresholds::default();
    let alerts = samples
        .last()
        .map(|sample| preview_alerts(sample, thresholds))
        .unwrap_or_default();
    orbit_runtime::SystemMonitorSnapshot {
        node_id: "preview".to_owned(),
        hostname: inventory.hostname.clone(),
        sampled_at_unix: samples.last().map(|sample| sample.captured_at_unix),
        samples,
        alerts,
        thresholds,
    }
}

fn preview_monitor_overview(
    current: &orbit_runtime::SystemMonitorSnapshot,
) -> orbit_runtime::SystemMonitorOverview {
    let now = preview_monitor_now();
    let thresholds = orbit_runtime::SystemAlertThresholds::default();
    let mut hosts = Vec::new();
    if let (Some(latest), Some(sampled_at_unix)) = (current.samples.last(), current.sampled_at_unix)
    {
        hosts.push(orbit_runtime::SystemHostMonitorSummary {
            node_id: current.node_id.clone(),
            hostname: current.hostname.clone(),
            sampled_at_unix,
            sample_count: current.samples.len(),
            latest: latest.clone(),
            alerts: current.alerts.clone(),
        });
    }
    hosts.extend(
        [
            (
                "preview-db",
                "db-primary",
                now.saturating_sub(3),
                120,
                Some(61),
                Some(88),
                Some(72),
            ),
            (
                "preview-build",
                "build-runner-03",
                now.saturating_sub(8),
                240,
                Some(93),
                Some(72),
                Some(83),
            ),
        ]
        .into_iter()
        .map(
            |(node_id, hostname, sampled_at_unix, sample_count, cpu, memory, disk)| {
                let latest = orbit_runtime::SystemMetricSample {
                    captured_at_unix: sampled_at_unix,
                    cpu_load_1m: cpu.map(|value| value as f32 / 100.0 * 8.0),
                    cpu_usage_percent: cpu,
                    memory_used: memory
                        .map(|value| 16 * 1024 * 1024 * 1024 * u64::from(value) / 100),
                    memory_total: Some(16 * 1024 * 1024 * 1024),
                    memory_percent: memory,
                    disk_used: disk.map(|value| 128 * 1024 * 1024 * 1024 * u64::from(value) / 100),
                    disk_total: Some(128 * 1024 * 1024 * 1024),
                    disk_percent: disk,
                    network_rx_bytes: Some(8_200_000_000),
                    network_tx_bytes: Some(3_400_000_000),
                    network_rx_rate: Some(2_100_000),
                    network_tx_rate: Some(840_000),
                    cpu_total_ticks: Some(22_000_000),
                    cpu_idle_ticks: Some(17_500_000),
                };
                let alerts = preview_alerts(&latest, thresholds);
                orbit_runtime::SystemHostMonitorSummary {
                    node_id: node_id.to_owned(),
                    hostname: hostname.to_owned(),
                    sampled_at_unix,
                    sample_count,
                    latest,
                    alerts,
                }
            },
        ),
    );
    let active_alert_count = hosts.iter().map(|host| host.alerts.len()).sum();
    orbit_runtime::SystemMonitorOverview {
        generated_at_unix: now,
        hosts,
        active_alert_count,
    }
}

fn preview_alerts(
    sample: &orbit_runtime::SystemMetricSample,
    thresholds: orbit_runtime::SystemAlertThresholds,
) -> Vec<orbit_runtime::SystemAlert> {
    let mut alerts = Vec::new();
    let checks = [
        (
            orbit_runtime::SystemAlertKind::Cpu,
            "CPU",
            sample.cpu_usage_percent,
            thresholds.cpu_percent,
        ),
        (
            orbit_runtime::SystemAlertKind::Memory,
            "内存",
            sample.memory_percent,
            thresholds.memory_percent,
        ),
        (
            orbit_runtime::SystemAlertKind::Disk,
            "系统盘",
            sample.disk_percent,
            thresholds.disk_percent,
        ),
    ];
    for (kind, label, metric, threshold) in checks {
        let Some(metric) = metric else {
            continue;
        };
        if metric < threshold {
            continue;
        }
        let level = if metric >= threshold.saturating_add(10).min(100) {
            orbit_runtime::SystemAlertLevel::Critical
        } else {
            orbit_runtime::SystemAlertLevel::Warning
        };
        alerts.push(orbit_runtime::SystemAlert {
            kind,
            level,
            metric_percent: metric,
            threshold_percent: threshold,
            message: format!(
                "{label} {metric}% 已触发{}阈值（{threshold}%）",
                match level {
                    orbit_runtime::SystemAlertLevel::Warning => "告警",
                    orbit_runtime::SystemAlertLevel::Critical => "严重",
                }
            ),
        });
    }
    alerts
}

fn format_monitor_window(first: u64, last: u64) -> String {
    let seconds = last.saturating_sub(first).max(1);
    if seconds < 60 {
        format!("最近 {seconds} 秒")
    } else if seconds < 3_600 {
        format!("最近 {} 分 {} 秒", seconds / 60, seconds % 60)
    } else {
        format!(
            "最近 {} 小时 {} 分",
            seconds / 3_600,
            (seconds % 3_600) / 60
        )
    }
}

fn format_monitor_age(timestamp: u64) -> String {
    let age = preview_monitor_now().saturating_sub(timestamp);
    if age == 0 {
        "刚刚".to_owned()
    } else if age < 60 {
        format!("{age} 秒前")
    } else if age < 3_600 {
        format!("{} 分钟前", age / 60)
    } else if age < 86_400 {
        format!("{} 小时前", age / 3_600)
    } else {
        format!("{} 天前", age / 86_400)
    }
}

fn format_rate(bytes_per_second: u64) -> String {
    format!("{}/s", format_size(bytes_per_second))
}

fn system_trend_card(
    id: &'static str,
    title: &'static str,
    value: String,
    detail: &str,
    values: &[f32],
    maximum: f32,
    tone: Hsla,
) -> AnyElement {
    v_flex()
        .id(id)
        .flex_1()
        .min_w(px(0.))
        .gap(px(5.))
        .rounded(px(8.))
        .bg(theme::surface())
        .border_1()
        .border_color(theme::hairline_soft())
        .px(px(9.))
        .py(px(8.))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(10.))
                        .font_medium()
                        .text_color(theme::text_muted())
                        .child(title),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(11.))
                        .font_semibold()
                        .text_color(theme::text_strong())
                        .child(value),
                ),
        )
        .child(
            div()
                .text_size(px(9.))
                .text_color(theme::text_faint())
                .child(detail.to_owned()),
        )
        .child(system_sparkline(values, maximum, tone))
        .test_support()
        .into_any_element()
}

fn system_sparkline(values: &[f32], maximum: f32, tone: Hsla) -> AnyElement {
    let maximum = maximum.max(1.0);
    let recent = values
        .iter()
        .rev()
        .take(48)
        .copied()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>();
    h_flex()
        .w_full()
        .h(px(34.))
        .items_end()
        .gap(px(2.))
        .overflow_hidden()
        .when(recent.is_empty(), |this| {
            this.child(
                div()
                    .text_size(px(9.5))
                    .text_color(theme::text_faint())
                    .child("等待采样…"),
            )
        })
        .children(recent.into_iter().map(|value| {
            let ratio = if value.is_finite() {
                (value / maximum).clamp(0., 1.)
            } else {
                0.
            };
            div()
                .w(px(5.))
                .h(px(4. + 28. * ratio))
                .rounded(px(2.))
                .bg(tone.opacity(0.45 + 0.5 * ratio))
                .into_any_element()
        }))
        .into_any_element()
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

fn system_log_rows(logs: &[String], empty_message: &'static str) -> AnyElement {
    if logs.is_empty() {
        return system_empty_line(empty_message);
    }
    let start = logs.len().saturating_sub(60);
    v_flex()
        .id("system-log-list")
        .w_full()
        .max_h(px(230.))
        .overflow_y_scroll()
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

fn compact_number(value: u64) -> String {
    if value >= 1_000_000_000 {
        format!("{:.1}B", value as f64 / 1_000_000_000.)
    } else if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.)
    } else if value >= 1_000 {
        format!("{:.1}K", value as f64 / 1_000.)
    } else {
        value.to_string()
    }
}

fn unmount_allowed(target: &str) -> bool {
    let normalized = target.trim_end_matches('/');
    target.starts_with('/')
        && !matches!(
            normalized,
            "" | "/boot"
                | "/boot/efi"
                | "/dev"
                | "/etc"
                | "/home"
                | "/proc"
                | "/root"
                | "/run"
                | "/sys"
                | "/usr"
                | "/var"
        )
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

#[cfg(test)]
mod helper_tests {
    use orbit_runtime::SystemAlertLevel;

    use super::{
        SystemInventory, compact_number, format_monitor_window, preview_compose_diff,
        preview_compose_snapshot, preview_compose_snapshots, preview_monitor_overview,
        preview_monitor_snapshot, unmount_allowed,
    };

    #[test]
    fn unmount_allowed_protects_system_mount_points() {
        assert!(unmount_allowed("/mnt/data"));
        assert!(unmount_allowed("/srv/backup"));
        assert!(!unmount_allowed("/"));
        assert!(!unmount_allowed("/boot"));
        assert!(!unmount_allowed("/home"));
        assert!(!unmount_allowed("/var"));
        assert!(!unmount_allowed("relative"));
        assert!(!unmount_allowed(""));
    }

    #[test]
    fn compact_number_formats_inode_counts() {
        assert_eq!(compact_number(999), "999");
        assert_eq!(compact_number(1_500), "1.5K");
        assert_eq!(compact_number(2_500_000), "2.5M");
        assert_eq!(compact_number(3_000_000_000), "3.0B");
    }

    #[test]
    fn preview_monitor_history_and_multi_host_alerts_are_consistent() {
        let inventory = SystemInventory {
            hostname: "edge-gateway-01".to_owned(),
            captured_at_unix: Some(1_798_734_000),
            memory_total: Some(16 * 1024 * 1024 * 1024),
            disk_total: Some(128 * 1024 * 1024 * 1024),
            ..SystemInventory::default()
        };
        let snapshot = preview_monitor_snapshot(&inventory);
        assert_eq!(snapshot.samples.len(), 36);
        assert_eq!(snapshot.hostname, "edge-gateway-01");
        assert_eq!(
            snapshot.samples.last().expect("latest").captured_at_unix,
            1_798_734_000
        );
        assert_eq!(snapshot.samples[0].captured_at_unix, 1_798_733_825);
        assert_eq!(
            snapshot.samples[1].captured_at_unix - snapshot.samples[0].captured_at_unix,
            5
        );
        assert!(snapshot.alerts.is_empty());
        assert_eq!(
            snapshot.thresholds,
            orbit_runtime::SystemAlertThresholds::default()
        );
        assert_eq!(
            format_monitor_window(snapshot.samples[0].captured_at_unix, 1_798_734_000),
            "最近 2 分 55 秒"
        );

        let overview = preview_monitor_overview(&snapshot);
        assert_eq!(overview.hosts.len(), 3);
        assert_eq!(overview.active_alert_count, 2);
        assert_eq!(overview.hosts[0].hostname, "edge-gateway-01");
        assert_eq!(
            overview.hosts[0].latest,
            *snapshot.samples.last().expect("latest")
        );
        let db = overview
            .hosts
            .iter()
            .find(|host| host.hostname == "db-primary")
            .expect("database host");
        assert!(db.alerts.iter().any(|alert| {
            alert.kind == orbit_runtime::SystemAlertKind::Memory
                && alert.level == SystemAlertLevel::Warning
        }));
        let build = overview
            .hosts
            .iter()
            .find(|host| host.hostname == "build-runner-03")
            .expect("build host");
        assert!(build.alerts.iter().any(|alert| {
            alert.kind == orbit_runtime::SystemAlertKind::Cpu
                && alert.level == SystemAlertLevel::Critical
        }));
    }

    #[test]
    fn preview_compose_snapshots_and_diff_cover_config_image_and_status_changes() {
        let snapshots =
            preview_compose_snapshots("edge-stack", "running(2)", "/srv/edge/compose.yaml");
        assert_eq!(snapshots.len(), 2);
        assert_eq!(snapshots[0].project, "edge-stack");
        assert_eq!(snapshots[0].config_files.len(), 1);
        assert_eq!(snapshots[0].services.len(), 2);

        let current = preview_compose_snapshot(
            "edge-stack",
            "running(3)",
            "/srv/edge/compose.yaml,/srv/edge/prod.yaml",
            "preview-current".to_owned(),
            1_798_734_000,
            orbit_runtime::ComposeSnapshotReason::Manual,
            9,
        );
        let diff = preview_compose_diff(&snapshots[1], &current);
        assert!(diff.has_changes());
        assert_eq!(diff.services_added, vec!["scheduler"]);
        assert_eq!(diff.config_changes.len(), 2);
        assert!(
            diff.config_changes
                .iter()
                .any(|change| { change.kind == orbit_runtime::ComposeFileChangeKind::Modified })
        );
        assert!(
            diff.config_changes
                .iter()
                .any(|change| { change.kind == orbit_runtime::ComposeFileChangeKind::Added })
        );
        assert!(
            diff.service_changes
                .iter()
                .any(|change| change.service == "gateway"
                    && change.configured_image_before.as_deref() == Some("nginx:1.27")
                    && change.configured_image_after.as_deref() == Some("nginx:1.28"))
        );
        assert!(diff.service_changes.iter().any(|change| {
            change.service == "worker" && !change.running_before && change.running_after
        }));
        let same = preview_compose_diff(&current, &current);
        assert!(!same.has_changes());
    }
}

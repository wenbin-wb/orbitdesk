use orbit_domain::{AuthMethod, MachineProtocol, MachineStatus, PublicMachine};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppSection {
    Fleet,
    Terminal,
    Files,
    Notes,
    System,
    Logs,
    KnownHosts,
    Ai,
    Snippets,
    Trash,
    Sync,
    RemoteDesktop,
    Apps,
}

impl AppSection {
    pub const ALL: [Self; 13] = [
        Self::Fleet,
        Self::Terminal,
        Self::Files,
        Self::Notes,
        Self::System,
        Self::Logs,
        Self::KnownHosts,
        Self::Ai,
        Self::Snippets,
        Self::Trash,
        Self::Sync,
        Self::RemoteDesktop,
        Self::Apps,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Fleet => "fleet",
            Self::Terminal => "terminal",
            Self::Files => "files",
            Self::Notes => "notes",
            Self::System => "system",
            Self::Logs => "logs",
            Self::KnownHosts => "known-hosts",
            Self::Ai => "ai",
            Self::Snippets => "snippets",
            Self::Trash => "trash",
            Self::Sync => "sync",
            Self::RemoteDesktop => "remote-desktop",
            Self::Apps => "apps",
        }
    }

    pub fn from_id(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|section| section.id() == value)
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Fleet => "群",
            Self::Terminal => "终",
            Self::Files => "文",
            Self::Notes => "记",
            Self::System => "系",
            Self::Logs => "志",
            Self::KnownHosts => "钥",
            Self::Ai => "智",
            Self::Snippets => "令",
            Self::Trash => "收",
            Self::Sync => "云",
            Self::RemoteDesktop => "桌",
            Self::Apps => "应",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fleet => "机群总览",
            Self::Terminal => "原生终端",
            Self::Files => "文件工作台",
            Self::Notes => "笔记",
            Self::System => "系统中心",
            Self::Logs => "会话日志",
            Self::KnownHosts => "已知主机",
            Self::Ai => "AI 助手",
            Self::Snippets => "快捷指令",
            Self::Trash => "回收站",
            Self::Sync => "云同步与备份",
            Self::RemoteDesktop => "远程桌面",
            Self::Apps => "应用中心",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Fleet => "节点、凭据、标签与在线状态",
            Self::Terminal => "GPUI 原生终端与 SSH 会话",
            Self::Files => "SFTP、传输队列与下载替代预览",
            Self::Notes => "Markdown 笔记、文件夹与主机上下文",
            Self::System => "存储、网络、服务与 Docker",
            Self::Logs => "SSH 会话输出与回滚记录",
            Self::KnownHosts => "已固定主机指纹与信任状态",
            Self::Ai => "模型会话、知识库与工具审批",
            Self::Snippets => "常用命令片段与一键发送到终端",
            Self::Trash => "保留策略、批量还原与安全清理",
            Self::Sync => "加密云同步目标、托管备份与保留策略",
            Self::RemoteDesktop => "VNC 图形会话、SSH 隧道与剪贴板桥接",
            Self::Apps => "离线组件、签名信任、更新检查与脱敏审计",
        }
    }

    pub const fn phase_note(self) -> &'static str {
        match self {
            Self::Fleet => "节点列表、状态与远程入口已接入本地工作区。",
            Self::Terminal => "终端状态机与 SSH 协议层已就绪，交互式输入与多标签正在接入。",
            Self::Files => "流式 SFTP 正在接入；富预览首版统一改为下载后本机打开。",
            Self::Notes => "文件夹、Markdown 预览与主机引用已接入。",
            Self::System => "只读主机盘点与受控系统操作正在接入。",
            Self::Logs => "终端会话输出保留最近 200 KB，可复制或清空。",
            Self::KnownHosts => "集中查看已固定指纹，探测新指纹或重置信任。",
            Self::Ai => "流式模型会话、知识库与工具审批正在接入。",
            Self::Snippets => "保存常用命令片段，一键发送到当前 SSH 会话。",
            Self::Trash => "本机文件、笔记与远端元数据统一进入回收站。",
            Self::Sync => "WebDAV、GitHub Gist 与 S3 加密同步，以及本地托管备份生命周期管理。",
            Self::RemoteDesktop => {
                "复用 VNC 原生帧缓冲与 SSH 隧道，提供可输入、可缩放与只读门控的远程桌面。"
            }
            Self::Apps => "离线组件验证、事务安装、签名信任注册表、更新检查与脱敏审计已接入。",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeStatus {
    Online,
    Offline,
    Unchecked,
}

impl NodeStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Online => "在线",
            Self::Offline => "离线",
            Self::Unchecked => "未探测",
        }
    }

    pub const fn is_online(self) -> bool {
        matches!(self, Self::Online)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSummary {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub protocol: MachineProtocol,
    pub user: String,
    pub os: String,
    pub region: String,
    pub latency_ms: Option<u16>,
    pub status: NodeStatus,
    pub auth_method: AuthMethod,
    pub has_credential: bool,
    pub has_key_certificate: bool,
    pub key_certificate: String,
    pub has_totp_secret: bool,
    pub proxy_jump: String,
    pub group: String,
    pub remark: String,
    pub tags: Vec<String>,
    pub is_top: bool,
    pub position: i64,
    pub server_alive_interval: u32,
    pub server_alive_count_max: u32,
    pub identities_only: bool,
    pub outbound_proxy_mode: orbit_domain::SshOutboundProxyMode,
    pub outbound_proxy_host: String,
    pub outbound_proxy_port: u16,
    pub outbound_proxy_username: String,
    pub outbound_proxy_command: String,
    pub identity_agent: String,
    pub forward_agent: bool,
    pub has_proxy_password: bool,
    pub host_key_fingerprint: String,
    pub host_key_algorithm: String,
    pub host_key_verified_at: i64,
}

impl NodeSummary {
    pub fn from_public(machine: &PublicMachine) -> Self {
        let status = match machine.status {
            MachineStatus::Online => NodeStatus::Online,
            MachineStatus::Offline => NodeStatus::Offline,
            MachineStatus::Unchecked => NodeStatus::Unchecked,
        };
        let os = match (machine.protocol, machine.login_shell.trim()) {
            (MachineProtocol::Ssh, "") => "SSH 节点".to_owned(),
            (MachineProtocol::Ssh, shell) => format!("Shell · {shell}"),
            (MachineProtocol::Ftp, _) => "FTP 文件传输".to_owned(),
            (MachineProtocol::Ftps, _) => "FTPS · AUTH TLS".to_owned(),
            (MachineProtocol::Telnet, _) => "Telnet 明文会话".to_owned(),
        };
        let region = if machine.group_id.trim().is_empty() {
            "未分组".to_owned()
        } else {
            format!("分组 · {}", machine.group_id.trim())
        };
        Self {
            id: machine.id.to_string(),
            name: if machine.name.trim().is_empty() {
                machine.host.clone()
            } else {
                machine.name.clone()
            },
            host: machine.host.clone(),
            port: machine.port,
            protocol: machine.protocol,
            user: machine.user.clone(),
            os,
            region,
            latency_ms: machine
                .latency_ms
                .and_then(|value| u16::try_from(value).ok()),
            status,
            auth_method: machine.auth_method,
            has_credential: machine.has_credential,
            has_key_certificate: machine.has_key_certificate,
            key_certificate: machine.key_certificate.clone(),
            has_totp_secret: machine.has_totp_secret,
            proxy_jump: machine.proxy_jump.to_string(),
            group: machine.group_id.clone(),
            remark: machine.remark.clone(),
            tags: machine.tags.clone(),
            is_top: machine.is_top,
            position: machine.position,
            server_alive_interval: machine.server_alive_interval,
            server_alive_count_max: machine.server_alive_count_max,
            identities_only: machine.identities_only,
            outbound_proxy_mode: machine.outbound_proxy_mode,
            outbound_proxy_host: machine.outbound_proxy_host.clone(),
            outbound_proxy_port: machine.outbound_proxy_port,
            outbound_proxy_username: machine.outbound_proxy_username.clone(),
            outbound_proxy_command: machine.outbound_proxy_command.clone(),
            identity_agent: machine.identity_agent.clone(),
            forward_agent: machine.forward_agent,
            has_proxy_password: machine.has_proxy_password,
            host_key_fingerprint: machine.host_key.fingerprint.trim().to_owned(),
            host_key_algorithm: machine.host_key.algorithm.trim().to_owned(),
            host_key_verified_at: machine.host_key.verified_at,
        }
    }

    pub fn endpoint(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }

    pub fn is_online(&self) -> bool {
        self.status.is_online()
    }

    pub const fn supports_terminal(&self) -> bool {
        self.protocol.supports_terminal()
    }

    pub const fn supports_files(&self) -> bool {
        self.protocol.supports_files()
    }

    pub const fn supports_ssh_features(&self) -> bool {
        matches!(self.protocol, MachineProtocol::Ssh)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserAction {
    Ready {
        node_id: String,
        endpoint: String,
    },
    BlockedOffline {
        node_id: String,
    },
    BlockedProtocol {
        node_id: String,
        protocol: MachineProtocol,
    },
    NoNode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrbitViewModel {
    pub nodes: Vec<NodeSummary>,
    pub selected_node: Option<usize>,
    pub active_section: AppSection,
    pub last_browser_action: Option<BrowserAction>,
    pub activity: String,
}

impl OrbitViewModel {
    pub fn from_machines(machines: &[PublicMachine]) -> Self {
        let nodes = machines
            .iter()
            .map(NodeSummary::from_public)
            .collect::<Vec<_>>();
        let selected_node = (!nodes.is_empty()).then_some(0);
        let activity = if nodes.is_empty() {
            "本地工作区已打开 · 当前没有节点".to_owned()
        } else {
            format!("已从本地 SQLite 工作区加载 {} 个节点", nodes.len())
        };
        Self {
            nodes,
            selected_node,
            active_section: AppSection::Fleet,
            last_browser_action: None,
            activity,
        }
    }

    pub fn demo() -> Self {
        let nodes = vec![
            NodeSummary {
                id: "edge-gateway-01".into(),
                name: "edge-gateway-01".into(),
                host: "10.0.12.8".into(),
                port: 22,
                protocol: MachineProtocol::Ssh,
                user: "ops".into(),
                os: "Linux · Debian 12".into(),
                region: "华东 · 上海".into(),
                latency_ms: Some(22),
                status: NodeStatus::Online,
                auth_method: AuthMethod::Password,
                has_credential: true,
                has_key_certificate: false,
                key_certificate: String::new(),
                has_totp_secret: false,
                proxy_jump: String::new(),
                group: "生产".into(),
                remark: String::new(),
                tags: vec!["gateway".into(), "prod".into()],
                is_top: true,
                position: 0,
                server_alive_interval: 60,
                server_alive_count_max: 3,
                identities_only: false,
                outbound_proxy_mode: orbit_domain::SshOutboundProxyMode::Direct,
                outbound_proxy_host: String::new(),
                outbound_proxy_port: 0,
                outbound_proxy_username: String::new(),
                outbound_proxy_command: String::new(),
                identity_agent: String::new(),
                forward_agent: false,
                has_proxy_password: false,
                host_key_fingerprint: "SHA256:8rT2kXH1mQ0vYb7uWz9pLc3fJd6sNq4eA5oBgE1".into(),
                host_key_algorithm: "ssh-ed25519".into(),
                host_key_verified_at: 1_767_000_000,
            },
            NodeSummary {
                id: "staging-db-02".into(),
                name: "staging-db-02".into(),
                host: "10.0.24.16".into(),
                port: 2222,
                protocol: MachineProtocol::Ssh,
                user: "deploy".into(),
                os: "Linux · Ubuntu 24.04".into(),
                region: "华北 · 北京".into(),
                latency_ms: Some(34),
                status: NodeStatus::Online,
                auth_method: AuthMethod::Password,
                has_credential: true,
                has_key_certificate: false,
                key_certificate: String::new(),
                has_totp_secret: false,
                proxy_jump: String::new(),
                group: "预发".into(),
                remark: String::new(),
                tags: vec!["database".into(), "staging".into()],
                is_top: false,
                position: 1,
                server_alive_interval: 30,
                server_alive_count_max: 3,
                identities_only: true,
                outbound_proxy_mode: orbit_domain::SshOutboundProxyMode::Direct,
                outbound_proxy_host: String::new(),
                outbound_proxy_port: 0,
                outbound_proxy_username: String::new(),
                outbound_proxy_command: String::new(),
                identity_agent: String::new(),
                forward_agent: false,
                has_proxy_password: false,
                host_key_fingerprint: "SHA256:Pq4mZ7cLw2nR8tYu3vXs6kHd9fGa1bJc5eNiO0".into(),
                host_key_algorithm: "ssh-ed25519".into(),
                host_key_verified_at: 1_766_980_000,
            },
            NodeSummary {
                id: "gpu-lab-03".into(),
                name: "gpu-lab-03".into(),
                host: "10.0.36.41".into(),
                port: 22,
                protocol: MachineProtocol::Ssh,
                user: "researcher".into(),
                os: "Linux · Rocky Linux 9".into(),
                region: "华南 · 深圳".into(),
                latency_ms: None,
                status: NodeStatus::Offline,
                auth_method: AuthMethod::Key,
                has_credential: true,
                has_key_certificate: false,
                key_certificate: String::new(),
                has_totp_secret: false,
                proxy_jump: String::new(),
                group: "生产".into(),
                remark: String::new(),
                tags: vec!["gpu".into(), "research".into()],
                is_top: false,
                position: 2,
                server_alive_interval: 60,
                server_alive_count_max: 3,
                identities_only: false,
                outbound_proxy_mode: orbit_domain::SshOutboundProxyMode::Direct,
                outbound_proxy_host: String::new(),
                outbound_proxy_port: 0,
                outbound_proxy_username: String::new(),
                outbound_proxy_command: String::new(),
                identity_agent: String::new(),
                forward_agent: false,
                has_proxy_password: false,
                host_key_fingerprint: String::new(),
                host_key_algorithm: String::new(),
                host_key_verified_at: 0,
            },
            NodeSummary {
                id: "nu-jump-01".into(),
                name: "nu-jump-01".into(),
                host: "203.0.113.9".into(),
                port: 22,
                protocol: MachineProtocol::Ssh,
                user: "jump".into(),
                os: "FreeBSD · 14".into(),
                region: "公网 · 东京".into(),
                latency_ms: Some(48),
                status: NodeStatus::Online,
                auth_method: AuthMethod::Key,
                has_credential: true,
                has_key_certificate: false,
                key_certificate: String::new(),
                has_totp_secret: false,
                proxy_jump: "ops@10.0.12.8:22".into(),
                group: "边界".into(),
                remark: "边界跳板".into(),
                tags: vec!["jump".into(), "edge".into()],
                is_top: true,
                position: 3,
                server_alive_interval: 60,
                server_alive_count_max: 3,
                identities_only: true,
                outbound_proxy_mode: orbit_domain::SshOutboundProxyMode::Direct,
                outbound_proxy_host: String::new(),
                outbound_proxy_port: 0,
                outbound_proxy_username: String::new(),
                outbound_proxy_command: String::new(),
                identity_agent: String::new(),
                forward_agent: false,
                has_proxy_password: false,
                host_key_fingerprint: "SHA256:Zk9sW2pXb6mQc4nRt8yVf1hJd3gLa5eUo7iN".into(),
                host_key_algorithm: "ssh-rsa".into(),
                host_key_verified_at: 1_766_950_000,
            },
        ];

        Self {
            nodes,
            selected_node: Some(0),
            active_section: AppSection::Fleet,
            last_browser_action: None,
            activity: "本地工作区已就绪 · 已同步 4 台节点的在线状态".into(),
        }
    }

    pub fn selected(&self) -> Option<&NodeSummary> {
        self.selected_node.and_then(|index| self.nodes.get(index))
    }

    pub fn online_count(&self) -> usize {
        self.nodes.iter().filter(|node| node.is_online()).count()
    }

    pub fn offline_count(&self) -> usize {
        self.nodes.len() - self.online_count()
    }

    pub fn average_latency_ms(&self) -> Option<u16> {
        let mut total = 0u32;
        let mut count = 0u32;
        for latency in self.nodes.iter().filter_map(|node| node.latency_ms) {
            total += u32::from(latency);
            count += 1;
        }
        total.checked_div(count).map(|value| value as u16)
    }

    pub fn replace_nodes(&mut self, machines: &[PublicMachine]) {
        let selected_id = self.selected().map(|node| node.id.clone());
        self.nodes = machines.iter().map(NodeSummary::from_public).collect();
        self.selected_node = selected_id
            .and_then(|id| self.nodes.iter().position(|node| node.id == id))
            .or_else(|| (!self.nodes.is_empty()).then_some(0));
        self.last_browser_action = None;
        self.activity = if self.nodes.is_empty() {
            "本地工作区已刷新 · 当前没有节点".to_owned()
        } else {
            format!("已从本地 SQLite 工作区刷新 {} 个节点", self.nodes.len())
        };
    }

    pub fn select_section(&mut self, section: AppSection) {
        self.active_section = section;
        self.activity = format!("已切换到 {}", section.label());
    }

    pub fn select_node(&mut self, index: usize) -> bool {
        let Some(node) = self.nodes.get(index) else {
            return false;
        };
        self.selected_node = Some(index);
        self.last_browser_action = None;
        self.activity = format!("已选择节点 {} · {}", node.name, node.endpoint());
        true
    }

    pub fn toggle_selected_status(&mut self) -> Option<NodeStatus> {
        let index = self.selected_node?;
        let node = self.nodes.get_mut(index)?;
        node.status = match node.status {
            NodeStatus::Online | NodeStatus::Unchecked => {
                node.latency_ms = None;
                NodeStatus::Offline
            }
            NodeStatus::Offline => {
                node.latency_ms = Some(22);
                NodeStatus::Online
            }
        };
        let name = node.name.clone();
        let status = node.status;
        self.last_browser_action = None;
        self.activity = match status {
            NodeStatus::Online => format!("{name} 已恢复在线，远程入口已解锁"),
            NodeStatus::Offline => format!("{name} 已切换为离线，远程入口已门控"),
            NodeStatus::Unchecked => format!("{name} 尚未探测"),
        };
        Some(status)
    }

    pub fn prepare_intranet_open(&mut self) -> BrowserAction {
        let Some(index) = self.selected_node else {
            self.last_browser_action = Some(BrowserAction::NoNode);
            self.activity = "请先选择一个节点".into();
            return BrowserAction::NoNode;
        };
        let Some(node) = self.nodes.get(index) else {
            self.last_browser_action = Some(BrowserAction::NoNode);
            self.activity = "当前节点不存在".into();
            return BrowserAction::NoNode;
        };

        if !node.is_online() {
            let action = BrowserAction::BlockedOffline {
                node_id: node.id.clone(),
            };
            self.activity = format!("{} 当前离线，无法打开服务器内网地址", node.name);
            self.last_browser_action = Some(action.clone());
            return action;
        }
        if !node.supports_ssh_features() {
            let action = BrowserAction::BlockedProtocol {
                node_id: node.id.clone(),
                protocol: node.protocol,
            };
            self.activity = format!(
                "{} 使用 {}，不支持 SSH 隧道浏览器；请改用支持的文件或终端入口",
                node.name,
                node.protocol.label()
            );
            self.last_browser_action = Some(action.clone());
            return action;
        }

        let action = BrowserAction::Ready {
            node_id: node.id.clone(),
            endpoint: node.endpoint(),
        };
        self.activity = format!(
            "已准备经 {} 打开内网：SSH SOCKS + 本机 Chromium 独立 Profile",
            node.name
        );
        self.last_browser_action = Some(action.clone());
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_workspace_has_expected_counts_and_safe_defaults() {
        let model = OrbitViewModel::demo();
        assert_eq!(model.nodes.len(), 4);
        assert_eq!(model.online_count(), 3);
        assert_eq!(model.offline_count(), 1);
        assert_eq!(model.average_latency_ms(), Some(34));
        assert_eq!(
            model.selected().map(|node| node.id.as_str()),
            Some("edge-gateway-01")
        );
        assert_eq!(model.active_section, AppSection::Fleet);
    }

    #[test]
    fn app_sections_include_apps_center_with_stable_id_and_label() {
        assert_eq!(AppSection::ALL.len(), 13);
        assert_eq!(AppSection::ALL.last(), Some(&AppSection::Apps));
        assert_eq!(AppSection::Apps.id(), "apps");
        assert_eq!(AppSection::Apps.label(), "应用中心");
        assert_eq!(AppSection::from_id("system"), Some(AppSection::System));
        assert_eq!(AppSection::from_id("unknown"), None);
        assert!(
            AppSection::ALL
                .iter()
                .all(|section| !section.id().is_empty())
        );
    }

    #[test]
    fn selecting_nodes_and_sections_updates_state_and_resets_browser_intent() {
        let mut model = OrbitViewModel::demo();
        assert!(model.select_node(1));
        assert_eq!(model.selected_node, Some(1));
        assert_eq!(
            model.selected().map(|node| node.endpoint()),
            Some("deploy@10.0.24.16:2222".into())
        );
        model.prepare_intranet_open();
        assert!(model.last_browser_action.is_some());

        model.select_node(2);
        assert_eq!(model.selected_node, Some(2));
        assert!(model.last_browser_action.is_none());
        assert!(!model.select_node(99));
        assert_eq!(model.selected_node, Some(2));

        model.select_section(AppSection::Terminal);
        assert_eq!(model.active_section, AppSection::Terminal);
        assert!(model.activity.contains("原生终端"));
    }

    #[test]
    fn offline_nodes_block_intranet_browser_until_restored() {
        let mut model = OrbitViewModel::demo();
        model.select_node(2);
        assert_eq!(model.selected().unwrap().status, NodeStatus::Offline);

        let blocked = model.prepare_intranet_open();
        assert_eq!(
            blocked,
            BrowserAction::BlockedOffline {
                node_id: "gpu-lab-03".into()
            }
        );
        assert!(model.activity.contains("离线"));

        assert_eq!(model.toggle_selected_status(), Some(NodeStatus::Online));
        let ready = model.prepare_intranet_open();
        assert_eq!(
            ready,
            BrowserAction::Ready {
                node_id: "gpu-lab-03".into(),
                endpoint: "researcher@10.0.36.41:22".into()
            }
        );
        assert!(model.activity.contains("SSH SOCKS"));
    }

    #[test]
    fn toggling_online_node_offline_clears_previous_browser_intent() {
        let mut model = OrbitViewModel::demo();
        model.prepare_intranet_open();
        assert!(model.last_browser_action.is_some());

        assert_eq!(model.toggle_selected_status(), Some(NodeStatus::Offline));
        assert!(model.last_browser_action.is_none());
        assert_eq!(model.selected().unwrap().latency_ms, None);
        assert!(model.activity.contains("离线"));
    }

    #[test]
    fn empty_workspace_returns_no_node_action() {
        let mut model = OrbitViewModel::demo();
        model.nodes.clear();
        model.selected_node = None;
        assert_eq!(model.prepare_intranet_open(), BrowserAction::NoNode);
        assert_eq!(model.average_latency_ms(), None);
    }

    #[test]
    fn non_ssh_protocols_expose_only_capability_safe_entries() {
        let mut model = OrbitViewModel::demo();
        model.nodes[0].protocol = MachineProtocol::Ftp;
        model.nodes[0].port = 21;
        assert!(model.nodes[0].supports_files());
        assert!(!model.nodes[0].supports_terminal());
        assert!(!model.nodes[0].supports_ssh_features());
        assert_eq!(
            model.prepare_intranet_open(),
            BrowserAction::BlockedProtocol {
                node_id: "edge-gateway-01".into(),
                protocol: MachineProtocol::Ftp,
            }
        );
        assert!(model.activity.contains("不支持 SSH 隧道浏览器"));

        model.nodes[0].protocol = MachineProtocol::Telnet;
        model.nodes[0].port = 23;
        assert!(model.nodes[0].supports_terminal());
        assert!(!model.nodes[0].supports_files());
        assert!(matches!(
            model.prepare_intranet_open(),
            BrowserAction::BlockedProtocol {
                protocol: MachineProtocol::Telnet,
                ..
            }
        ));
    }
}

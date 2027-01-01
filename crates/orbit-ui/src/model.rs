use orbit_domain::{AuthMethod, MachineStatus, PublicMachine};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppSection {
    Fleet,
    Terminal,
    Files,
    System,
    Logs,
    KnownHosts,
    Ai,
    Snippets,
}

impl AppSection {
    pub const ALL: [Self; 8] = [
        Self::Fleet,
        Self::Terminal,
        Self::Files,
        Self::System,
        Self::Logs,
        Self::KnownHosts,
        Self::Ai,
        Self::Snippets,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Fleet => "fleet",
            Self::Terminal => "terminal",
            Self::Files => "files",
            Self::System => "system",
            Self::Logs => "logs",
            Self::KnownHosts => "known-hosts",
            Self::Ai => "ai",
            Self::Snippets => "snippets",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Fleet => "群",
            Self::Terminal => "终",
            Self::Files => "文",
            Self::System => "系",
            Self::Logs => "志",
            Self::KnownHosts => "钥",
            Self::Ai => "智",
            Self::Snippets => "令",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fleet => "机群总览",
            Self::Terminal => "原生终端",
            Self::Files => "文件工作台",
            Self::System => "系统中心",
            Self::Logs => "会话日志",
            Self::KnownHosts => "已知主机",
            Self::Ai => "AI 助手",
            Self::Snippets => "快捷指令",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Fleet => "节点、凭据、标签与在线状态",
            Self::Terminal => "GPUI 原生终端与 SSH 会话",
            Self::Files => "SFTP、传输队列与下载替代预览",
            Self::System => "存储、网络、服务与 Docker",
            Self::Logs => "SSH 会话输出与回滚记录",
            Self::KnownHosts => "已固定主机指纹与信任状态",
            Self::Ai => "模型会话、知识库与工具审批",
            Self::Snippets => "常用命令片段与一键发送到终端",
        }
    }

    pub const fn phase_note(self) -> &'static str {
        match self {
            Self::Fleet => "节点列表、状态与远程入口已接入本地工作区。",
            Self::Terminal => "终端状态机与 SSH 协议层已就绪，交互式输入与多标签正在接入。",
            Self::Files => "流式 SFTP 正在接入；富预览首版统一改为下载后本机打开。",
            Self::System => "只读主机盘点与受控系统操作正在接入。",
            Self::Logs => "终端会话输出保留最近 200 KB，可复制或清空。",
            Self::KnownHosts => "集中查看已固定指纹，探测新指纹或重置信任。",
            Self::Ai => "流式模型会话、知识库与工具审批正在接入。",
            Self::Snippets => "保存常用命令片段，一键发送到当前 SSH 会话。",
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
    pub user: String,
    pub os: String,
    pub region: String,
    pub latency_ms: Option<u16>,
    pub status: NodeStatus,
    pub auth_method: AuthMethod,
    pub has_credential: bool,
    pub proxy_jump: String,
    pub group: String,
    pub remark: String,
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
        let os = if machine.login_shell.trim().is_empty() {
            "SSH 节点".to_owned()
        } else {
            format!("Shell · {}", machine.login_shell.trim())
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
            user: machine.user.clone(),
            os,
            region,
            latency_ms: machine
                .latency_ms
                .and_then(|value| u16::try_from(value).ok()),
            status,
            auth_method: machine.auth_method,
            has_credential: machine.has_credential,
            proxy_jump: machine.proxy_jump.to_string(),
            group: machine.group_id.clone(),
            remark: machine.remark.clone(),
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserAction {
    Ready { node_id: String, endpoint: String },
    BlockedOffline { node_id: String },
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
                user: "ops".into(),
                os: "Linux · Debian 12".into(),
                region: "华东 · 上海".into(),
                latency_ms: Some(22),
                status: NodeStatus::Online,
                auth_method: AuthMethod::Password,
                has_credential: true,
                proxy_jump: String::new(),
                group: "生产".into(),
                remark: String::new(),
                host_key_fingerprint: "SHA256:8rT2kXH1mQ0vYb7uWz9pLc3fJd6sNq4eA5oBgE1".into(),
                host_key_algorithm: "ssh-ed25519".into(),
                host_key_verified_at: 1_767_000_000,
            },
            NodeSummary {
                id: "staging-db-02".into(),
                name: "staging-db-02".into(),
                host: "10.0.24.16".into(),
                port: 2222,
                user: "deploy".into(),
                os: "Linux · Ubuntu 24.04".into(),
                region: "华北 · 北京".into(),
                latency_ms: Some(34),
                status: NodeStatus::Online,
                auth_method: AuthMethod::Password,
                has_credential: true,
                proxy_jump: String::new(),
                group: "预发".into(),
                remark: String::new(),
                host_key_fingerprint: "SHA256:Pq4mZ7cLw2nR8tYu3vXs6kHd9fGa1bJc5eNiO0".into(),
                host_key_algorithm: "ssh-ed25519".into(),
                host_key_verified_at: 1_766_980_000,
            },
            NodeSummary {
                id: "gpu-lab-03".into(),
                name: "gpu-lab-03".into(),
                host: "10.0.36.41".into(),
                port: 22,
                user: "researcher".into(),
                os: "Linux · Rocky Linux 9".into(),
                region: "华南 · 深圳".into(),
                latency_ms: None,
                status: NodeStatus::Offline,
                auth_method: AuthMethod::Key,
                has_credential: true,
                proxy_jump: String::new(),
                group: "生产".into(),
                remark: String::new(),
                host_key_fingerprint: String::new(),
                host_key_algorithm: String::new(),
                host_key_verified_at: 0,
            },
            NodeSummary {
                id: "nu-jump-01".into(),
                name: "nu-jump-01".into(),
                host: "203.0.113.9".into(),
                port: 22,
                user: "jump".into(),
                os: "FreeBSD · 14".into(),
                region: "公网 · 东京".into(),
                latency_ms: Some(48),
                status: NodeStatus::Online,
                auth_method: AuthMethod::Key,
                has_credential: true,
                proxy_jump: "ops@10.0.12.8:22".into(),
                group: "边界".into(),
                remark: "边界跳板".into(),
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
}

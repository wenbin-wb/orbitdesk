//! 设置对话框：集中管理界面、MCP、终端与监控偏好，并展示工作区信息。

use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use orbit_runtime::{
    DownloadRetentionPolicy, MAX_DOWNLOAD_MAX_AGE_DAYS, MAX_DOWNLOAD_MAX_TOTAL_BYTES,
    MIN_DOWNLOAD_MAX_AGE_DAYS, MIN_DOWNLOAD_MAX_TOTAL_BYTES, McpAccessLevel, McpAuditEvent,
    McpAuditOutcome, McpRisk, McpRuntimeConfig, McpRuntimeStatus, generate_mcp_token,
};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum McpConfirmAction {
    SaveDangerous,
}

const DOWNLOAD_MIB: u64 = 1024 * 1024;

pub(super) struct DownloadRetentionUi {
    pub(super) max_age_input: Option<Entity<InputState>>,
    pub(super) max_mib_input: Option<Entity<InputState>>,
    pub(super) preview: bool,
    pub(super) notice: Option<String>,
    pub(super) error: Option<String>,
}

impl DownloadRetentionUi {
    pub(super) fn empty() -> Self {
        Self {
            max_age_input: None,
            max_mib_input: None,
            preview: false,
            notice: None,
            error: None,
        }
    }
}

pub(super) struct McpSettingsUi {
    pub(super) config: McpRuntimeConfig,
    pub(super) running: bool,
    pub(super) local_addr: Option<SocketAddr>,
    pub(super) active_tasks: usize,
    pub(super) active_forwards: usize,
    pub(super) active_proxies: usize,
    pub(super) last_error: Option<String>,
    pub(super) port_input: Option<Entity<InputState>>,
    pub(super) loaded: bool,
    pub(super) preview: bool,
    pub(super) token_visible: bool,
    pub(super) dirty: bool,
    pub(super) rotate_confirm: bool,
    pub(super) pending_confirm: Option<McpConfirmAction>,
    pub(super) notice: Option<String>,
    pub(super) error: Option<String>,
}

impl McpSettingsUi {
    pub(super) fn empty() -> Self {
        Self {
            config: McpRuntimeConfig::default(),
            running: false,
            local_addr: None,
            active_tasks: 0,
            active_forwards: 0,
            active_proxies: 0,
            last_error: None,
            port_input: None,
            loaded: false,
            preview: false,
            token_visible: false,
            dirty: false,
            rotate_confirm: false,
            pending_confirm: None,
            notice: None,
            error: None,
        }
    }

    pub(super) fn preview() -> Self {
        let now = preview_now_ms();
        Self {
            config: McpRuntimeConfig {
                enabled: false,
                access_level: McpAccessLevel::Observe,
                port: 0,
                token: "odmcp_preview_only_not_a_real_token".to_owned(),
                allowed_host_ids: Vec::new(),
                audit: vec![
                    McpAuditEvent {
                        timestamp_ms: now - 28_000,
                        tool: "list_hosts".to_owned(),
                        risk: McpRisk::ReadOnly,
                        outcome: McpAuditOutcome::Allowed,
                        error_code: None,
                    },
                    McpAuditEvent {
                        timestamp_ms: now - 12_000,
                        tool: "write_file".to_owned(),
                        risk: McpRisk::Write,
                        outcome: McpAuditOutcome::Denied,
                        error_code: Some("OBSERVE_MODE".to_owned()),
                    },
                ],
            },
            running: false,
            local_addr: None,
            active_tasks: 0,
            active_forwards: 0,
            active_proxies: 0,
            last_error: None,
            port_input: None,
            loaded: true,
            preview: true,
            token_visible: false,
            dirty: false,
            rotate_confirm: false,
            pending_confirm: None,
            notice: None,
            error: None,
        }
    }

    fn apply_status(&mut self, status: McpRuntimeStatus) {
        self.config = status.config;
        self.running = status.running;
        self.local_addr = status.local_addr;
        self.active_tasks = status.active_tasks;
        self.active_forwards = status.active_forwards;
        self.active_proxies = status.active_proxies;
        self.last_error = status.last_error;
        self.loaded = true;
        self.dirty = false;
        self.rotate_confirm = false;
    }
}

impl OrbitShell {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = true;
        self.ensure_mcp_settings_inputs(window, cx);
        self.ensure_download_retention_inputs(window, cx);
        self.refresh_download_retention_policy(window, cx);
        let preview_workspace = !self.is_runtime_open();
        if !self.mcp_settings.loaded || self.mcp_settings.preview != preview_workspace {
            self.refresh_mcp_settings(window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.mcp_settings.pending_confirm = None;
        self.mcp_settings.rotate_confirm = false;
        cx.notify();
    }

    pub(super) fn ensure_download_retention_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.download_policy.max_age_input.is_none() {
            self.download_policy.max_age_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("1–365 天")));
        }
        if self.download_policy.max_mib_input.is_none() {
            self.download_policy.max_mib_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder("16–1048576 MiB")));
        }
    }

    pub(super) fn refresh_download_retention_policy(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_download_retention_inputs(window, cx);
        let (policy, preview, error) = match self.open_runtime() {
            Some(runtime) => match runtime.download_retention_policy_blocking() {
                Ok(policy) => (policy, false, None),
                Err(error) => (
                    DownloadRetentionPolicy::default(),
                    false,
                    Some(format!("读取下载缓存策略失败 ({}): {error}", error.code())),
                ),
            },
            None => (DownloadRetentionPolicy::default(), true, None),
        };
        self.download_policy.preview = preview;
        self.download_policy.error = error;
        self.download_policy.notice = None;
        if let Some(input) = &self.download_policy.max_age_input {
            input.update(cx, |input, cx| {
                input.set_value(policy.max_age_days.to_string(), window, cx);
            });
        }
        if let Some(input) = &self.download_policy.max_mib_input {
            input.update(cx, |input, cx| {
                input.set_value(
                    (policy.max_total_bytes / DOWNLOAD_MIB).to_string(),
                    window,
                    cx,
                );
            });
        }
        cx.notify();
    }

    pub(super) fn save_download_retention_policy(&mut self, cx: &mut Context<Self>) {
        let age_text = self
            .download_policy
            .max_age_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let mib_text = self
            .download_policy
            .max_mib_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let policy = (|| -> Result<DownloadRetentionPolicy, String> {
            let max_age_days = age_text
                .parse::<u32>()
                .map_err(|_| "保留天数必须是整数".to_owned())?;
            let max_mib = mib_text
                .parse::<u64>()
                .map_err(|_| "缓存容量必须是整数 MiB".to_owned())?;
            let max_total_bytes = max_mib
                .checked_mul(DOWNLOAD_MIB)
                .ok_or_else(|| "缓存容量超出范围".to_owned())?;
            let policy = DownloadRetentionPolicy {
                max_age_days,
                max_total_bytes,
            };
            policy.validate().map_err(|error| error.to_string())?;
            Ok(policy)
        })();
        let policy = match policy {
            Ok(policy) => policy,
            Err(message) => {
                self.download_policy.error = Some(message);
                self.download_policy.notice = None;
                cx.notify();
                return;
            }
        };
        if self.download_policy.preview {
            self.download_policy.error = None;
            self.download_policy.notice = Some(format!(
                "预览模式：策略将在解锁真实工作区后保存（{} 天 / {} MiB）",
                policy.max_age_days,
                policy.max_total_bytes / DOWNLOAD_MIB
            ));
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.download_policy.error = Some("当前工作区未解锁，无法保存下载缓存策略".to_owned());
            self.download_policy.notice = None;
            cx.notify();
            return;
        };
        match runtime.save_download_retention_policy_blocking(policy) {
            Ok(()) => {
                self.download_policy.error = None;
                self.download_policy.notice = Some(format!(
                    "下载缓存策略已保存：保留 {} 天，最多 {} MiB",
                    policy.max_age_days,
                    policy.max_total_bytes / DOWNLOAD_MIB
                ));
            }
            Err(error) => {
                self.download_policy.error =
                    Some(format!("保存下载缓存策略失败 ({}): {error}", error.code()));
                self.download_policy.notice = None;
            }
        }
        cx.notify();
    }

    pub(super) fn ensure_mcp_settings_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mcp_settings.port_input.is_none() {
            self.mcp_settings.port_input =
                Some(cx.new(|cx| {
                    InputState::new(window, cx).placeholder("127.0.0.1 端口；0 = 自动分配")
                }));
        } else {
            return;
        }
        if self.mcp_settings.loaded {
            self.sync_mcp_port_input(window, cx);
        }
    }

    pub(super) fn refresh_mcp_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_mcp_settings_inputs(window, cx);
        if let Some(runtime) = self.open_runtime() {
            match runtime.mcp_status_blocking() {
                Ok(status) => {
                    self.mcp_settings.preview = false;
                    self.mcp_settings.apply_status(status);
                    self.mcp_settings.error = None;
                }
                Err(error) => {
                    self.mcp_settings.preview = false;
                    self.mcp_settings.loaded = false;
                    self.mcp_settings.error =
                        Some(format!("读取 MCP 配置失败 ({}): {error}", error.code()));
                    self.mcp_settings.notice = None;
                }
            }
        } else {
            let keep_preview = self.mcp_settings.preview && self.mcp_settings.loaded;
            if !keep_preview {
                let preview = McpSettingsUi::preview();
                let port_input = self.mcp_settings.port_input.take();
                self.mcp_settings = preview;
                self.mcp_settings.port_input = port_input;
            }
            self.mcp_settings.error = None;
        }
        self.sync_mcp_port_input(window, cx);
        cx.notify();
    }

    fn sync_mcp_port_input(&self, window: &mut Window, cx: &mut App) {
        if let Some(input) = self.mcp_settings.port_input.as_ref() {
            input.update(cx, |state, cx| {
                state.set_value(self.mcp_settings.config.port.to_string(), window, cx);
            });
        }
    }

    fn mcp_port_from_input(&self, cx: &App) -> Result<u16, String> {
        let value = self
            .mcp_settings
            .port_input
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_else(|| self.mcp_settings.config.port.to_string());
        if value.is_empty() {
            return Ok(0);
        }
        value
            .parse::<u16>()
            .map_err(|_| "MCP 端口必须是 0–65535 的整数（0 表示自动分配）".to_owned())
    }

    pub(super) fn toggle_mcp_enabled(&mut self, cx: &mut Context<Self>) {
        self.mcp_settings.config.enabled = !self.mcp_settings.config.enabled;
        self.mcp_settings.dirty = true;
        self.mcp_settings.pending_confirm = None;
        self.mcp_settings.notice = None;
        self.mcp_settings.error = None;
        cx.notify();
    }

    pub(super) fn set_mcp_access_level(&mut self, level: McpAccessLevel, cx: &mut Context<Self>) {
        self.mcp_settings.config.access_level = level;
        self.mcp_settings.dirty = true;
        self.mcp_settings.pending_confirm = None;
        self.mcp_settings.notice = None;
        self.mcp_settings.error = None;
        cx.notify();
    }

    pub(super) fn toggle_mcp_allowed_host(&mut self, host_id: String, cx: &mut Context<Self>) {
        let allowed = &mut self.mcp_settings.config.allowed_host_ids;
        if let Some(index) = allowed.iter().position(|id| id == &host_id) {
            allowed.remove(index);
        } else {
            allowed.push(host_id);
        }
        self.mcp_settings.dirty = true;
        self.mcp_settings.pending_confirm = None;
        self.mcp_settings.notice = None;
        self.mcp_settings.error = None;
        cx.notify();
    }

    pub(super) fn toggle_mcp_token_visibility(&mut self, cx: &mut Context<Self>) {
        self.mcp_settings.token_visible = !self.mcp_settings.token_visible;
        cx.notify();
    }

    pub(super) fn copy_mcp_token(&mut self, cx: &mut Context<Self>) {
        let token = self.mcp_settings.config.token.clone();
        if token.is_empty() {
            self.mcp_settings.error = Some("当前没有可复制的 MCP Token".to_owned());
            cx.notify();
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(token));
        self.mcp_settings.error = None;
        self.mcp_settings.notice = Some("MCP Token 已复制到本机剪贴板".to_owned());
        cx.notify();
    }

    pub(super) fn request_rotate_mcp_token(&mut self, cx: &mut Context<Self>) {
        self.mcp_settings.rotate_confirm = true;
        self.mcp_settings.pending_confirm = None;
        self.mcp_settings.notice = None;
        self.mcp_settings.error = None;
        cx.notify();
    }

    pub(super) fn cancel_rotate_mcp_token(&mut self, cx: &mut Context<Self>) {
        self.mcp_settings.rotate_confirm = false;
        cx.notify();
    }

    pub(super) fn confirm_rotate_mcp_token(&mut self, cx: &mut Context<Self>) {
        self.mcp_settings.rotate_confirm = false;
        if self.mcp_settings.preview {
            match generate_mcp_token() {
                Ok(token) => {
                    self.mcp_settings.config.token = token;
                    self.mcp_settings.token_visible = false;
                    self.mcp_settings.error = None;
                    self.mcp_settings.notice =
                        Some("预览模式：已轮换演示 Token（不会影响真实服务）".to_owned());
                }
                Err(error) => {
                    self.mcp_settings.error = Some(error.to_string());
                    self.mcp_settings.notice = None;
                }
            }
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.mcp_settings.error = Some("当前工作区不可写".to_owned());
            cx.notify();
            return;
        };
        match runtime.rotate_mcp_token_blocking() {
            Ok(config) => {
                self.mcp_settings.config.token = config.token;
                self.mcp_settings.token_visible = false;
                self.mcp_settings.running = false;
                self.mcp_settings.local_addr = None;
                self.mcp_settings.error = None;
                self.mcp_settings.notice =
                    Some("MCP Token 已轮换；运行中的 HTTP 服务已停止，需重新启动".to_owned());
                self.sync_mcp_port_input_dummy();
            }
            Err(error) => {
                self.mcp_settings.error =
                    Some(format!("轮换 MCP Token 失败 ({}): {error}", error.code()));
                self.mcp_settings.notice = None;
            }
        }
        cx.notify();
    }

    fn sync_mcp_port_input_dummy(&self) {}

    pub(super) fn request_save_mcp_settings(&mut self, cx: &mut Context<Self>) {
        if self.mcp_settings.error.is_some() {
            self.mcp_settings.error = None;
        }
        let port = match self.mcp_port_from_input(cx) {
            Ok(port) => port,
            Err(error) => {
                self.mcp_settings.error = Some(error);
                self.mcp_settings.notice = None;
                cx.notify();
                return;
            }
        };
        self.mcp_settings.config.port = port;
        self.mcp_settings.dirty = true;
        let dangerous = self.mcp_settings.config.enabled
            || self.mcp_settings.config.access_level != McpAccessLevel::Observe;
        if dangerous {
            self.mcp_settings.pending_confirm = Some(McpConfirmAction::SaveDangerous);
            self.mcp_settings.rotate_confirm = false;
            self.mcp_settings.notice = None;
            self.mcp_settings.error = None;
            cx.notify();
            return;
        }
        self.commit_mcp_settings(cx);
    }

    pub(super) fn cancel_mcp_confirm(&mut self, cx: &mut Context<Self>) {
        self.mcp_settings.pending_confirm = None;
        cx.notify();
    }

    pub(super) fn confirm_save_mcp_settings(&mut self, cx: &mut Context<Self>) {
        self.mcp_settings.pending_confirm = None;
        self.commit_mcp_settings(cx);
    }

    fn commit_mcp_settings(&mut self, cx: &mut Context<Self>) {
        if self.mcp_settings.preview {
            self.mcp_settings.dirty = false;
            self.mcp_settings.error = None;
            self.mcp_settings.notice = Some(
                "预览模式：MCP 演示配置已保存到内存，绝不会创建监听端口或启动后台服务".to_owned(),
            );
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.mcp_settings.error = Some("当前工作区不可写".to_owned());
            cx.notify();
            return;
        };
        let config = self.mcp_settings.config.clone();
        match runtime.save_mcp_config_blocking(config) {
            Ok(saved) => {
                self.mcp_settings.config = saved;
                self.mcp_settings.dirty = false;
                self.mcp_settings.error = None;
                self.mcp_settings.notice = Some(
                    "MCP 配置已加密保存；如修改了访问级别、端口或 Token，请重新启动服务".to_owned(),
                );
                if let Ok(status) = runtime.mcp_status_blocking() {
                    self.mcp_settings.apply_status(status);
                }
            }
            Err(error) => {
                self.mcp_settings.error =
                    Some(format!("保存 MCP 配置失败 ({}): {error}", error.code()));
                self.mcp_settings.notice = None;
            }
        }
        cx.notify();
    }

    pub(super) fn start_mcp_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mcp_settings.preview {
            self.sync_mcp_port_input(window, cx);
            self.mcp_settings.running = false;
            self.mcp_settings.local_addr = None;
            self.mcp_settings.error = None;
            self.mcp_settings.notice =
                Some("预览模式：已校验演示配置，但不会启动真实监听或后台服务".to_owned());
            cx.notify();
            return;
        }
        if self.mcp_settings.dirty {
            self.mcp_settings.error = Some("请先保存 MCP 配置，再启动服务".to_owned());
            self.mcp_settings.notice = None;
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            self.mcp_settings.error = Some("当前工作区不可写".to_owned());
            cx.notify();
            return;
        };
        match runtime.start_mcp_server_blocking() {
            Ok(status) => {
                self.mcp_settings.apply_status(status);
                let addr = self
                    .mcp_settings
                    .local_addr
                    .map(|addr| addr.to_string())
                    .unwrap_or_else(|| "127.0.0.1".to_owned());
                self.mcp_settings.error = None;
                self.mcp_settings.notice = Some(format!("MCP HTTP 服务已启动 · {addr}"));
            }
            Err(error) => {
                self.mcp_settings.error =
                    Some(format!("启动 MCP 服务失败 ({}): {error}", error.code()));
                self.mcp_settings.notice = None;
                self.mcp_settings.last_error = Some(error.to_string());
            }
        }
        cx.notify();
    }

    pub(super) fn stop_mcp_server(&mut self, cx: &mut Context<Self>) {
        if self.mcp_settings.preview {
            self.mcp_settings.running = false;
            self.mcp_settings.local_addr = None;
            self.mcp_settings.notice = Some("预览模式：没有真实 MCP 服务在运行".to_owned());
            cx.notify();
            return;
        }
        let Some(runtime) = self.open_runtime() else {
            return;
        };
        match runtime.stop_mcp_server_blocking() {
            Ok(status) => {
                self.mcp_settings.apply_status(status);
                self.mcp_settings.error = None;
                self.mcp_settings.notice =
                    Some("MCP 服务已停止，后台任务、转发与代理已清理".to_owned());
            }
            Err(error) => {
                self.mcp_settings.error =
                    Some(format!("停止 MCP 服务失败 ({}): {error}", error.code()));
                self.mcp_settings.notice = None;
            }
        }
        cx.notify();
    }

    fn workspace_display_name(&self) -> &'static str {
        match &self.binding {
            RuntimeBinding::Demo => "预览工作区",
            RuntimeBinding::Open { .. } => "本地工作区",
            RuntimeBinding::Locked { .. } => "工作区已锁定",
            RuntimeBinding::Failed { .. } => "工作区异常",
        }
    }

    fn mcp_settings_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.mcp_settings;
        let running = state.running;
        let preview = state.preview;
        let enabled = state.config.enabled;
        let dirty = state.dirty;
        let access_level = state.config.access_level;
        let start_disabled = running || !enabled || dirty || preview;
        let stop_disabled = !running;
        let token_text = if state.token_visible {
            state.config.token.clone()
        } else if state.config.token.is_empty() {
            "尚未生成".to_owned()
        } else {
            "•".repeat(state.config.token.chars().count().min(32))
        };
        let status_text = if running {
            state
                .local_addr
                .map(|address| format!("运行中 · http://{address}/mcp"))
                .unwrap_or_else(|| "运行中 · 127.0.0.1".to_owned())
        } else {
            "未运行".to_owned()
        };
        let audit_rows = if state.config.audit.is_empty() {
            div()
                .py(px(6.))
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child("暂无 MCP 工具调用审计记录")
                .into_any_element()
        } else {
            v_flex()
                .id("mcp-audit-list")
                .w_full()
                .max_h(px(118.))
                .overflow_y_scroll()
                .gap(px(4.))
                .children(state.config.audit.iter().rev().take(20).map(|event| {
                    let risk_tone = match event.risk {
                        McpRisk::ReadOnly => theme::success(),
                        McpRisk::Write => theme::warning(),
                        McpRisk::Destructive => theme::danger(),
                    };
                    let outcome = match event.outcome {
                        McpAuditOutcome::Allowed => "允许",
                        McpAuditOutcome::Denied => "拒绝",
                        McpAuditOutcome::Failed => "失败",
                    };
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(7.))
                        .text_size(px(10.))
                        .child(
                            div()
                                .w(px(50.))
                                .flex_shrink_0()
                                .font_family("monospace")
                                .text_color(theme::text_faint())
                                .child(format!("{}s", event.timestamp_ms / 1000)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family("monospace")
                                .text_color(theme::text_body())
                                .child(event.tool.clone()),
                        )
                        .child(div().flex_shrink_0().text_color(risk_tone).child(
                            match event.risk {
                                McpRisk::ReadOnly => "只读",
                                McpRisk::Write => "写入",
                                McpRisk::Destructive => "高危",
                            },
                        ))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(if matches!(event.outcome, McpAuditOutcome::Allowed) {
                                    theme::success()
                                } else {
                                    theme::danger()
                                })
                                .child(outcome),
                        )
                        .when_some(event.error_code.clone(), |this, code| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("monospace")
                                    .text_color(theme::text_faint())
                                    .child(code),
                            )
                        })
                        .into_any_element()
                }))
                .into_any_element()
        };
        let host_rows = if self.model.nodes.is_empty() {
            div()
                .text_size(px(10.5))
                .text_color(theme::text_faint())
                .child("当前工作区没有主机；MCP 默认不授权任何远端目标")
                .into_any_element()
        } else {
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(px(5.))
                .children(self.model.nodes.iter().map(|node| {
                    let allowed = state.config.allowed_host_ids.contains(&node.id);
                    let host_id = node.id.clone();
                    h_flex()
                        .id(format!("mcp-host-{}", node.id))
                        .items_center()
                        .gap(px(5.))
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if allowed {
                            theme::accent().opacity(0.55)
                        } else {
                            theme::hairline_soft()
                        })
                        .bg(if allowed {
                            theme::accent().opacity(0.10)
                        } else {
                            theme::surface_inset()
                        })
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::surface_raised()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_mcp_allowed_host(host_id.clone(), cx);
                        }))
                        .child(theme::icon(
                            if allowed {
                                IconName::CircleCheck
                            } else {
                                IconName::Minus
                            },
                            12.,
                            if allowed {
                                theme::accent_bright()
                            } else {
                                theme::text_faint()
                            },
                        ))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if allowed {
                                    theme::text_body()
                                } else {
                                    theme::text_muted()
                                })
                                .child(node.name.clone()),
                        )
                        .test_support()
                        .into_any_element()
                }))
                .into_any_element()
        };
        let access_chip = |level: McpAccessLevel, label: &'static str| {
            let active = access_level == level;
            div()
                .id(format!(
                    "mcp-access-{}",
                    match level {
                        McpAccessLevel::Observe => "observe",
                        McpAccessLevel::Ask => "ask",
                        McpAccessLevel::All => "all",
                    }
                ))
                .px(px(9.))
                .py(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(if active {
                    theme::accent().opacity(0.6)
                } else {
                    theme::hairline_soft()
                })
                .bg(if active {
                    theme::accent().opacity(0.12)
                } else {
                    theme::surface_inset()
                })
                .cursor_pointer()
                .hover(|style| style.bg(theme::surface_raised()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_mcp_access_level(level, cx);
                }))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_medium()
                        .text_color(if active {
                            theme::accent_bright()
                        } else {
                            theme::text_muted()
                        })
                        .child(label),
                )
                .test_support()
                .into_any_element()
        };

        v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme::hairline_soft())
            .bg(theme::surface_raised().opacity(0.45))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .size(px(7.))
                            .rounded(px(999.))
                            .bg(if running {
                                theme::success()
                            } else {
                                theme::text_faint()
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(11.))
                            .font_medium()
                            .text_color(theme::text_body())
                            .child(status_text),
                    )
                    .child(
                        Button::new("mcp-save")
                            .secondary()
                            .h(px(27.))
                            .px(px(9.))
                            .rounded(px(6.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request_save_mcp_settings(cx);
                            }))
                            .label("保存配置"),
                    )
                    .child(
                        Button::new("mcp-start")
                            .primary()
                            .h(px(27.))
                            .px(px(9.))
                            .rounded(px(6.))
                            .disabled(start_disabled)
                            .tooltip(if preview {
                                "预览模式不会启动真实监听"
                            } else if dirty {
                                "请先保存配置"
                            } else if !enabled {
                                "请先启用 HTTP MCP"
                            } else {
                                "启动仅监听 127.0.0.1 的 MCP HTTP 服务"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_mcp_server(window, cx);
                            }))
                            .label("启动"),
                    )
                    .child(
                        Button::new("mcp-stop")
                            .secondary()
                            .h(px(27.))
                            .px(px(9.))
                            .rounded(px(6.))
                            .disabled(stop_disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.stop_mcp_server(cx);
                            }))
                            .label("停止"),
                    ),
            )
            .child(settings_row(
                "HTTP MCP",
                "默认关闭；仅在 127.0.0.1 监听并要求 Bearer Token",
                settings_toggle(
                    "mcp-enabled",
                    IconName::Power,
                    if enabled { "已启用" } else { "已关闭" },
                    enabled,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_mcp_enabled(cx);
                }))
                .test_support()
                .into_any_element(),
            ))
            .child(settings_row(
                "访问级别",
                "Observe 只读；Ask 逐次询问；All 自动执行所有授权工具",
                h_flex()
                    .items_center()
                    .gap(px(4.))
                    .child(access_chip(McpAccessLevel::Observe, "Observe"))
                    .child(access_chip(McpAccessLevel::Ask, "Ask"))
                    .child(access_chip(McpAccessLevel::All, "All"))
                    .into_any_element(),
            ))
            .child(settings_row(
                "监听端口",
                "0 表示自动分配；任何情况下都只绑定回环地址",
                div()
                    .w(px(128.))
                    .when_some(state.port_input.as_ref(), |this, input| {
                        this.child(Input::new(input).id("mcp-port-input").w_full())
                    })
                    .into_any_element(),
            ))
            .child(
                v_flex()
                    .w_full()
                    .gap(px(5.))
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
                                    .child("Bearer Token"),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("mcp-token-toggle")
                                    .ghost()
                                    .h(px(25.))
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_mcp_token_visibility(cx);
                                    }))
                                    .label(if state.token_visible { "隐藏" } else { "显示" }),
                            )
                            .child(
                                Button::new("mcp-token-copy")
                                    .ghost()
                                    .h(px(25.))
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_mcp_token(cx);
                                    }))
                                    .label("复制"),
                            )
                            .child(
                                Button::new("mcp-token-rotate")
                                    .secondary()
                                    .h(px(25.))
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.request_rotate_mcp_token(cx);
                                    }))
                                    .label("轮换"),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(theme::surface_inset())
                            .font_family("monospace")
                            .text_size(px(10.5))
                            .text_color(theme::text_body())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(token_text),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(theme::text_muted())
                            .child(format!(
                                "授权主机（{} / {}）",
                                state.config.allowed_host_ids.len(),
                                self.model.nodes.len()
                            )),
                    )
                    .child(host_rows),
            )
            .when_some(state.pending_confirm, |this, _| {
                let destructive = state.config.access_level == McpAccessLevel::All;
                this.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .p(px(9.))
                        .rounded(px(8.))
                        .bg(theme::warning().opacity(0.09))
                        .border_1()
                        .border_color(theme::warning().opacity(0.24))
                        .child(theme::icon(IconName::CircleAlert, 13., theme::warning()))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(10.5))
                                .text_color(theme::warning())
                                .child(if destructive {
                                    "All 模式会自动执行写入/高危工具；确认仅授权可信本地 Agent？"
                                } else {
                                    "该配置将开放写入类 MCP 工具访问授权主机，确认继续保存？"
                                }),
                        )
                        .child(
                            Button::new("mcp-save-cancel")
                                .ghost()
                                .h(px(25.))
                                .px(px(7.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_mcp_confirm(cx);
                                }))
                                .label("取消"),
                        )
                        .child(
                            Button::new("mcp-save-confirm")
                                .primary()
                                .h(px(25.))
                                .px(px(8.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_save_mcp_settings(cx);
                                }))
                                .label("确认保存"),
                        ),
                )
            })
            .when(state.rotate_confirm, |this| {
                this.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .p(px(9.))
                        .rounded(px(8.))
                        .bg(theme::warning().opacity(0.09))
                        .border_1()
                        .border_color(theme::warning().opacity(0.24))
                        .child(theme::icon(IconName::CircleAlert, 13., theme::warning()))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(10.5))
                                .text_color(theme::warning())
                                .child("轮换 Token 会立即停止正在运行的 MCP HTTP 服务"),
                        )
                        .child(
                            Button::new("mcp-token-rotate-cancel")
                                .ghost()
                                .h(px(25.))
                                .px(px(7.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_rotate_mcp_token(cx);
                                }))
                                .label("取消"),
                        )
                        .child(
                            Button::new("mcp-token-rotate-confirm")
                                .primary()
                                .h(px(25.))
                                .px(px(8.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_rotate_mcp_token(cx);
                                }))
                                .label("确认轮换"),
                        ),
                )
            })
            .when_some(state.notice.clone(), |this, notice| {
                this.child(
                    div()
                        .id("mcp-notice")
                        .w_full()
                        .child(notice_banner(
                            if preview {
                                theme::warning()
                            } else {
                                theme::success()
                            },
                            if preview {
                                IconName::Info
                            } else {
                                IconName::ShieldCheck
                            },
                            notice,
                        ))
                        .test_support(),
                )
            })
            .when_some(state.error.clone(), |this, error| {
                this.child(
                    div()
                        .id("mcp-error")
                        .w_full()
                        .child(notice_banner(
                            theme::danger(),
                            IconName::CircleAlert,
                            error,
                        ))
                        .test_support(),
                )
            })
            .when_some(state.last_error.clone(), |this, error| {
                this.child(notice_banner(
                    theme::danger(),
                    IconName::CircleAlert,
                    format!("最近服务错误：{error}"),
                ))
            })
            .child(
                v_flex()
                    .w_full()
                    .gap(px(5.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(theme::text_muted())
                                    .child("最近审计"),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme::text_faint())
                                    .child(format!(
                                        "任务 {} · 转发 {} · 代理 {}",
                                        state.active_tasks,
                                        state.active_forwards,
                                        state.active_proxies
                                    )),
                            ),
                    )
                    .child(audit_rows),
            )
            .child(
                div()
                    .text_size(px(9.5))
                    .text_color(theme::text_faint())
                    .child("CLI：orbit-desktop --mcp-stdio --data-dir <工作区目录>；stdio 模式同样要求先启用并配置授权主机。"),
            )
            .into_any_element()
    }

    pub(super) fn settings_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let workspace_name = self.workspace_display_name();
        let workspace_hint = self.workspace_hint();
        let auto_label = if self.system_auto_refresh {
            "已开启"
        } else {
            "已关闭"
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
                    .id("settings-dialog")
                    .w(px(640.))
                    .max_h(px(780.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::window_stroke())
                    .bg(theme::surface())
                    .test_support()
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
                                        IconName::Settings,
                                        16.,
                                        theme::text_body(),
                                    )),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_semibold()
                                            .text_color(theme::text_strong())
                                            .child("设置"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_muted())
                                            .child("界面、MCP、终端与监控偏好会立即生效并自动保存"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-close")
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::surface_raised()))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_settings(cx)))
                                    .child(theme::icon(IconName::X, 15., theme::text_muted()))
                                    .test_support(),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("settings-body")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .px(px(18.))
                            .py(px(14.))
                            .gap(px(10.))
                            .child(settings_section_caption("界面"))
                            .child(settings_row(
                                "主机视图",
                                "列表适合批量浏览，网格以卡片展示",
                                h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        settings_toggle(
                                            "settings-host-view-list",
                                            IconName::List,
                                            "列表",
                                            self.host_view == HostViewMode::List,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.host_view = HostViewMode::List;
                                            cx.notify();
                                        }))
                                        .test_support(),
                                    )
                                    .child(
                                        settings_toggle(
                                            "settings-host-view-grid",
                                            IconName::LayoutGrid,
                                            "网格",
                                            self.host_view == HostViewMode::Grid,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.host_view = HostViewMode::Grid;
                                            cx.notify();
                                        }))
                                        .test_support(),
                                    )
                                    .into_any_element(),
                            ))
                            .child(settings_row(
                                "桌面、外观与通知",
                                "外观模式、可访问性、Dock、通知分类与快捷键入口",
                                Button::new("settings-desktop-expand")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.desktop.desktop_settings_expanded =
                                            !this.desktop.desktop_settings_expanded;
                                        cx.notify();
                                    }))
                                    .label(if self.desktop.desktop_settings_expanded {
                                        "收起"
                                    } else {
                                        "展开"
                                    })
                                    .into_any_element(),
                            ))
                            .when(self.desktop.desktop_settings_expanded, |this| {
                                this.child(settings_section_caption("外观与可访问性"))
                                    .child(settings_row(
                                        "外观模式",
                                        "深色为默认；跟随系统会响应 macOS/Windows/Linux 外观变化",
                                        h_flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .children(theme::AppearanceMode::ALL.into_iter().map(
                                                |mode| {
                                                    let active =
                                                        self.desktop.appearance.mode == mode;
                                                    let icon = match mode {
                                                        theme::AppearanceMode::Dark => {
                                                            IconName::Moon
                                                        }
                                                        theme::AppearanceMode::Light => {
                                                            IconName::Sun
                                                        }
                                                        theme::AppearanceMode::System => {
                                                            IconName::SunMoon
                                                        }
                                                    };
                                                    settings_choice_button(
                                                        format!(
                                                            "settings-appearance-{}",
                                                            mode.id()
                                                        ),
                                                        icon,
                                                        mode.label(),
                                                        active,
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.set_appearance_mode(
                                                                mode, window, cx,
                                                            );
                                                        },
                                                    ))
                                                    .test_support()
                                                },
                                            ))
                                            .into_any_element(),
                                    ))
                                    .child(settings_row(
                                        "高对比",
                                        "增强文字、边框与控件轮廓对比度，不改动终端 ANSI 配色",
                                        Button::new("settings-high-contrast")
                                            .secondary()
                                            .h(px(28.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let enabled =
                                                    !this.desktop.appearance.high_contrast;
                                                this.set_high_contrast(enabled, window, cx);
                                            }))
                                            .label(if self.desktop.appearance.high_contrast {
                                                "已开启"
                                            } else {
                                                "已关闭"
                                            })
                                            .into_any_element(),
                                    ))
                                    .child(settings_row(
                                        "减少动效",
                                        "关闭通知脉冲与新增过渡动效，保留清晰的状态色和角标",
                                        Button::new("settings-reduced-motion")
                                            .secondary()
                                            .h(px(28.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let enabled =
                                                    !this.desktop.appearance.reduced_motion;
                                                this.set_reduced_motion(enabled, window, cx);
                                            }))
                                            .label(if self.desktop.appearance.reduced_motion {
                                                "已开启"
                                            } else {
                                                "已关闭"
                                            })
                                            .into_any_element(),
                                    ))
                                    .child(settings_row(
                                        "界面密度",
                                        "紧凑适合高信息密度；舒适会放宽侧栏、Dock 与列表行高",
                                        h_flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .child(
                                                settings_choice_button(
                                                    "settings-density-compact".to_owned(),
                                                    IconName::Gauge,
                                                    theme::UiDensity::Compact.label(),
                                                    self.desktop.appearance.density
                                                        == theme::UiDensity::Compact,
                                                )
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.set_ui_density(
                                                        theme::UiDensity::Compact,
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .test_support(),
                                            )
                                            .child(
                                                settings_choice_button(
                                                    "settings-density-comfortable".to_owned(),
                                                    IconName::SlidersHorizontal,
                                                    theme::UiDensity::Comfortable.label(),
                                                    self.desktop.appearance.density
                                                        == theme::UiDensity::Comfortable,
                                                )
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.set_ui_density(
                                                        theme::UiDensity::Comfortable,
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .test_support(),
                                            )
                                            .into_any_element(),
                                    ))
                                    .child(settings_section_caption("通知"))
                                    .child(settings_row(
                                        "免打扰",
                                        "开启后仍保留脱敏记录，但静默归档、不增加未读角标",
                                        Button::new("settings-dnd")
                                            .secondary()
                                            .h(px(28.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_notification_dnd(cx);
                                            }))
                                            .label(
                                                if self.desktop.notification_policy.do_not_disturb {
                                                    "已开启"
                                                } else {
                                                    "已关闭"
                                                },
                                            )
                                            .into_any_element(),
                                    ))
                                    .child(settings_row(
                                        "通知分类",
                                        "按来源订阅；关闭的分类不会写入通知中心",
                                        h_flex()
                                            .max_w(px(330.))
                                            .flex_wrap()
                                            .justify_end()
                                            .gap(px(4.))
                                            .children(NotificationCategory::ALL.into_iter().map(
                                                |category| {
                                                    let enabled = self
                                                        .desktop
                                                        .notification_policy
                                                        .allows(category);
                                                    settings_choice_button(
                                                        format!(
                                                            "settings-notify-{}",
                                                            category.id()
                                                        ),
                                                        category.icon(),
                                                        category.label(),
                                                        enabled,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.set_notification_category(
                                                            category, !enabled, cx,
                                                        );
                                                    }))
                                                    .test_support()
                                                },
                                            ))
                                            .into_any_element(),
                                    ))
                                    .child(settings_section_caption("桌面与 Dock"))
                                    .child(settings_row(
                                        "应用与 Dock",
                                        format!(
                                            "{} 个内置应用，{} 个固定到 Dock；支持隐藏、恢复与排序",
                                            self.desktop.apps.entries.len(),
                                            self.desktop.apps.pinned_sections().len()
                                        ),
                                        Button::new("settings-app-registry")
                                            .secondary()
                                            .h(px(28.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_desktop_apps(window, cx);
                                            }))
                                            .label("管理")
                                            .into_any_element(),
                                    ))
                                    .child(settings_row(
                                        "快捷键",
                                        "查看窗口内全局快捷键与终端按键边界",
                                        Button::new("settings-shortcuts")
                                            .secondary()
                                            .h(px(28.))
                                            .px(px(10.))
                                            .rounded(px(6.))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_shortcut_help_focused(window, cx);
                                            }))
                                            .label("查看")
                                            .into_any_element(),
                                    ))
                            })
                            .child(settings_section_caption("终端与监控"))
                            .child(settings_row(
                                "终端字号",
                                "9–20px，渲染、选区与 PTY 行列同步更新",
                                h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        settings_icon_action("settings-font-dec", IconName::Minus)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.zoom_terminal_font(-1.0, window, cx);
                                            }))
                                            .test_support(),
                                    )
                                    .child(
                                        div()
                                            .w(px(46.))
                                            .text_center()
                                            .font_family("monospace")
                                            .text_size(px(12.))
                                            .text_color(theme::text_body())
                                            .child(format!("{:.0}px", self.terminal_font_size)),
                                    )
                                    .child(
                                        settings_icon_action("settings-font-inc", IconName::Plus)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.zoom_terminal_font(1.0, window, cx);
                                            }))
                                            .test_support(),
                                    )
                                    .into_any_element(),
                            ))
                            .child(settings_row(
                                "终端配色",
                                "配色随工作区同步保存，所有终端标签即时刷新",
                                h_flex()
                                    .max_w(px(320.))
                                    .flex_wrap()
                                    .gap(px(4.))
                                    .children(TerminalThemeChoice::ALL.into_iter().map(|choice| {
                                        let active = self.terminal_layout.theme == choice;
                                        div()
                                            .id(format!("settings-terminal-theme-{}", choice.id()))
                                            .h(px(25.))
                                            .px(px(7.))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .rounded(px(6.))
                                            .when(active, |this| this.bg(theme::surface_hover()))
                                            .cursor_pointer()
                                            .hover(|style| style.bg(theme::surface_raised()))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_terminal_theme(choice, cx);
                                            }))
                                            .child(
                                                div()
                                                    .size(px(8.))
                                                    .rounded(px(999.))
                                                    .bg(theme::hex(choice.palette().background))
                                                    .border_1()
                                                    .border_color(theme::hairline()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(if active {
                                                        theme::text_strong()
                                                    } else {
                                                        theme::text_muted()
                                                    })
                                                    .child(choice.label()),
                                            )
                                            .test_support()
                                            .into_any_element()
                                    }))
                                    .into_any_element(),
                            ))
                            .child(settings_row(
                                "标签布局",
                                "垂直标签栏可收起为窄条，偏好仅保存本机",
                                h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        settings_toggle(
                                            "settings-terminal-tabs-horizontal",
                                            IconName::PanelTop,
                                            "水平",
                                            !self.terminal_layout.tabbar_vertical,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.terminal_layout.tabbar_vertical {
                                                this.toggle_terminal_tabbar_vertical(cx);
                                            }
                                        }))
                                        .test_support(),
                                    )
                                    .child(
                                        settings_toggle(
                                            "settings-terminal-tabs-vertical",
                                            IconName::PanelLeft,
                                            "垂直",
                                            self.terminal_layout.tabbar_vertical,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if !this.terminal_layout.tabbar_vertical {
                                                this.toggle_terminal_tabbar_vertical(cx);
                                            }
                                        }))
                                        .test_support(),
                                    )
                                    .into_any_element(),
                            ))
                            .child(settings_row(
                                "监控自动刷新",
                                "停留在系统页且已有盘点结果时每 5 秒重新采集",
                                Button::new("settings-auto-refresh")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_system_auto_refresh(cx);
                                    }))
                                    .label(auto_label)
                                    .into_any_element(),
                            ))
                            .child(settings_row(
                                "本地终端",
                                "自定义 Shell、cwd、args 与 env；敏感环境变量不写入日志",
                                Button::new("settings-local-terminal")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_local_terminal_settings(window, cx);
                                    }))
                                    .label("配置")
                                    .into_any_element(),
                            ))
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(4.))
                                    .child(settings_row(
                                        "下载缓存",
                                        format!(
                                            "保留 {MIN_DOWNLOAD_MAX_AGE_DAYS}–{MAX_DOWNLOAD_MAX_AGE_DAYS} 天、容量 {}–{} MiB；在文件工具栏执行清理",
                                            MIN_DOWNLOAD_MAX_TOTAL_BYTES / DOWNLOAD_MIB,
                                            MAX_DOWNLOAD_MAX_TOTAL_BYTES / DOWNLOAD_MIB,
                                        ),
                                        h_flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .child(
                                                div()
                                                    .w(px(68.))
                                                    .when_some(
                                                        self.download_policy.max_age_input.as_ref(),
                                                        |this, input| {
                                                            this.child(
                                                                Input::new(input)
                                                                    .id("settings-download-age")
                                                                    .w_full(),
                                                            )
                                                        },
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(theme::text_faint())
                                                    .child("天"),
                                            )
                                            .child(
                                                div()
                                                    .w(px(92.))
                                                    .when_some(
                                                        self.download_policy.max_mib_input.as_ref(),
                                                        |this, input| {
                                                            this.child(
                                                                Input::new(input)
                                                                    .id("settings-download-mib")
                                                                    .w_full(),
                                                            )
                                                        },
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(theme::text_faint())
                                                    .child("MiB"),
                                            )
                                            .child(
                                                Button::new("settings-download-save")
                                                    .secondary()
                                                    .h(px(28.))
                                                    .px(px(10.))
                                                    .rounded(px(6.))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.save_download_retention_policy(cx);
                                                    }))
                                                    .label("保存策略"),
                                            )
                                            .into_any_element(),
                                    ))
                                    .when_some(
                                        self.download_policy.error.clone(),
                                        |this, error| {
                                            this.child(
                                                div()
                                                    .id("settings-download-error")
                                                    .w_full()
                                                    .px(px(12.))
                                                    .text_size(px(10.5))
                                                    .text_color(theme::danger())
                                                    .child(error)
                                                    .test_support(),
                                            )
                                        },
                                    )
                                    .when_some(
                                        self.download_policy.notice.clone(),
                                        |this, notice| {
                                            this.child(
                                                div()
                                                    .id("settings-download-notice")
                                                    .w_full()
                                                    .px(px(12.))
                                                    .text_size(px(10.5))
                                                    .text_color(theme::success())
                                                    .child(notice)
                                                    .test_support(),
                                            )
                                        },
                                    ),
                            )
                            .child(settings_row(
                                "自定义终端配色",
                                if self.terminal_layout.theme == TerminalThemeChoice::Custom {
                                    "自定义配色正在使用；可继续编辑、预览或恢复 Orbit 默认"
                                } else if self.terminal_layout.persisted_custom_theme.is_some() {
                                    "已保存自定义配色；打开编辑器可重新应用或恢复默认"
                                } else {
                                    "自定义背景、前景、光标、选区与 ANSI 16 色，严格校验 #RRGGBB"
                                },
                                Button::new("settings-terminal-custom-open")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_terminal_custom_theme_editor(window, cx);
                                    }))
                                    .label(
                                        if self.terminal_layout.theme == TerminalThemeChoice::Custom {
                                            "编辑 / 使用中"
                                        } else {
                                            "编辑"
                                        },
                                    )
                                    .into_any_element(),
                            ))
                            .child(settings_row(
                                "关键词高亮",
                                format!(
                                    "{} 个已保存关键词 · 实时终端与回放网格同步高亮；颜色 {}",
                                    self.terminal_layout.keyword_highlights.keywords.len(),
                                    self.terminal_layout.keyword_highlights.color,
                                ),
                                Button::new("settings-terminal-keywords-open")
                                    .secondary()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_terminal_keyword_editor(window, cx);
                                    }))
                                    .label("编辑")
                                    .into_any_element(),
                            ))
                            .child(settings_section_caption("MCP 服务"))
                            .child(self.mcp_settings_section(cx))
                            .child(settings_section_caption("工作区"))
                            .child(
                                v_flex()
                                    .w_full()
                                    .flex_shrink_0()
                                    .gap(px(4.))
                                    .px(px(12.))
                                    .py(px(8.))
                                    .rounded(px(10.))
                                    .border_1()
                                    .border_color(theme::hairline_soft())
                                    .bg(theme::surface_raised().opacity(0.45))
                                    .child(settings_fact("工作区", workspace_name.to_owned()))
                                    .child(settings_fact("数据", workspace_hint))
                                    .child(settings_fact(
                                        "主机",
                                        format!(
                                            "{} 台 · {} 在线",
                                            self.model.nodes.len(),
                                            self.model.online_count()
                                        ),
                                    )),
                            ),
                    )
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
                                    .text_size(px(11.))
                                    .text_color(theme::text_faint())
                                    .child("偏好保存到本地工作区设置，不上传"),
                            )
                            .child(
                                Button::new("settings-done")
                                    .primary()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_settings(cx)))
                                    .label("完成"),
                            ),
                    ),
            )
            .when(self.terminal_layout.custom_theme_editor.is_some(), |this| {
                this.child(self.terminal_custom_theme_editor_overlay(cx))
            })
            .when(self.terminal_layout.keyword_editor.is_some(), |this| {
                this.child(self.terminal_keyword_editor_overlay(cx))
            })
            .into_any_element()
    }
}

fn settings_section_caption(label: &'static str) -> AnyElement {
    div()
        .pt(px(2.))
        .text_size(px(11.))
        .font_medium()
        .text_color(theme::text_faint())
        .child(label)
        .into_any_element()
}

fn settings_row(
    label: &'static str,
    hint: impl Into<SharedString>,
    control: AnyElement,
) -> AnyElement {
    let hint = hint.into();
    h_flex()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(12.))
        .px(px(12.))
        .py(theme::density_px(9., 12.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::hairline_soft())
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_medium()
                        .text_color(theme::text_body())
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::text_faint())
                        .child(hint),
                ),
        )
        .child(control)
        .into_any_element()
}

fn settings_fact(label: &'static str, value: String) -> AnyElement {
    h_flex()
        .w_full()
        .h(px(24.))
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_shrink_0()
                .w(px(56.))
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .text_color(theme::text_body())
                .child(value),
        )
        .into_any_element()
}

fn settings_toggle(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(5.))
        .rounded(px(6.))
        .when(active, |this| this.bg(theme::surface_hover()))
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_raised()))
        .child(theme::icon(
            icon,
            13.,
            if active {
                theme::text_strong()
            } else {
                theme::text_muted()
            },
        ))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(if active {
                    theme::text_strong()
                } else {
                    theme::text_muted()
                })
                .child(label),
        )
}

fn settings_choice_button(
    id: String,
    icon: IconName,
    label: &'static str,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(5.))
        .rounded(px(6.))
        .when(active, |this| this.bg(theme::surface_hover()))
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_raised()))
        .child(theme::icon(
            icon,
            13.,
            if active {
                theme::text_strong()
            } else {
                theme::text_muted()
            },
        ))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(if active {
                    theme::text_strong()
                } else {
                    theme::text_muted()
                })
                .child(label),
        )
}

fn settings_icon_action(id: &'static str, icon: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::hairline_soft())
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_raised()))
        .child(theme::icon(icon, 13., theme::text_body()))
}

fn preview_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

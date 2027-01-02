use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orbit_core::ports::NodeRepository as _;
use orbit_domain::{MachineId, MachineStatus, WorkspaceSettings};
use orbit_storage::SecretCodec;
use orbit_transport::{
    DirectTcpIpConnector, MAX_VNC_RECONNECT_ATTEMPTS, SshConnection, VncConfig, VncCutText,
    VncDesktopManager, VncDesktopSession, VncDesktopSnapshot, VncError, VncPointerEvent,
    VncSession,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::NativeRuntime;
use crate::browser::{browser_runtime, build_ssh_config_resolved};
use crate::error::RuntimeError;

const REMOTE_DESKTOP_TARGETS_SETTING_KEY: &str = "remoteDesktop.targetsEnc";
const MAX_TARGET_NAME_CHARS: usize = 128;
const MAX_VNC_PASSWORD_CHARS: usize = 128;
const MAX_CLIPBOARD_SEND_CHARS: usize = 4096;
const MAX_CLIPBOARD_SEND_BYTES: usize = 4096;
const DEFAULT_RECONNECT_ATTEMPTS: u32 = 3;
const DEFAULT_RECONNECT_DELAY: Duration = Duration::from_millis(500);

pub type RemoteDesktopSubscription = watch::Receiver<VncDesktopSnapshot>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RemoteDesktopTargetConfig {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub password: Option<String>,
    pub ssh_node_id: Option<String>,
    pub read_only: bool,
    pub fit_to_window: bool,
    pub scale_percent: u16,
}

impl Default for RemoteDesktopTargetConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            host: String::new(),
            port: 5900,
            password: None,
            ssh_node_id: None,
            read_only: false,
            fit_to_window: true,
            scale_percent: 100,
        }
    }
}

impl fmt::Debug for RemoteDesktopTargetConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteDesktopTargetConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("ssh_node_id", &self.ssh_node_id)
            .field("read_only", &self.read_only)
            .field("fit_to_window", &self.fit_to_window)
            .field("scale_percent", &self.scale_percent)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDesktopTestResult {
    pub server_name: String,
    pub width: u16,
    pub height: u16,
    pub negotiated_version: (u32, u32),
}

impl RemoteDesktopTargetConfig {
    pub fn validate(&self) -> Result<(), RuntimeError> {
        if self.id.trim().is_empty()
            || self.id.len() > 128
            || self
                .id
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(RuntimeError::InvalidArgument(
                "远程桌面目标 ID 格式无效".to_owned(),
            ));
        }
        self.validate_fields()
    }

    fn validate_fields(&self) -> Result<(), RuntimeError> {
        let name = self.name.trim();
        if name.is_empty()
            || name.chars().count() > MAX_TARGET_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(RuntimeError::InvalidArgument(
                "远程桌面目标名称无效".to_owned(),
            ));
        }
        VncConfig::new(self.host.trim(), self.port)
            .validate()
            .map_err(|error| RuntimeError::InvalidArgument(format!("远程桌面目标无效: {error}")))?;
        if let Some(password) = self.password.as_deref() {
            let length = password.chars().count();
            if length == 0
                || length > MAX_VNC_PASSWORD_CHARS
                || password.chars().any(char::is_control)
            {
                return Err(RuntimeError::InvalidArgument(
                    "VNC 口令必须是 1–128 个非控制字符".to_owned(),
                ));
            }
        }
        if let Some(node_id) = self.ssh_node_id.as_deref() {
            let node_id = node_id.trim();
            if node_id.is_empty()
                || node_id.len() > 128
                || node_id
                    .chars()
                    .any(|character| character.is_control() || character.is_whitespace())
            {
                return Err(RuntimeError::InvalidArgument(
                    "SSH 隧道节点 ID 格式无效".to_owned(),
                ));
            }
        }
        if !(25..=400).contains(&self.scale_percent) {
            return Err(RuntimeError::InvalidArgument(
                "远程桌面缩放必须在 25%–400% 之间".to_owned(),
            ));
        }
        Ok(())
    }

    fn normalized(mut self) -> Self {
        self.name = self.name.trim().to_owned();
        self.host = self.host.trim().to_owned();
        self.ssh_node_id = self
            .ssh_node_id
            .take()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        self
    }
}

struct ActiveRemoteDesktop {
    session: Arc<VncDesktopSession>,
    read_only: AtomicBool,
}

#[derive(Default)]
pub(crate) struct RemoteDesktopRegistry {
    sessions: Mutex<HashMap<String, Arc<ActiveRemoteDesktop>>>,
}

impl fmt::Debug for RemoteDesktopRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let targets = self
            .sessions
            .lock()
            .map(|sessions| sessions.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        formatter
            .debug_struct("RemoteDesktopRegistry")
            .field("targets", &targets)
            .finish()
    }
}

impl RemoteDesktopRegistry {
    fn insert(
        &self,
        target_id: String,
        session: VncDesktopSession,
        read_only: bool,
    ) -> Result<(), RuntimeError> {
        let active = Arc::new(ActiveRemoteDesktop {
            session: Arc::new(session),
            read_only: AtomicBool::new(read_only),
        });
        let previous = self
            .sessions
            .lock()
            .map_err(|_| RuntimeError::Internal("远程桌面会话锁已损坏".to_owned()))?
            .insert(target_id, active);
        drop(previous);
        Ok(())
    }

    fn get(&self, target_id: &str) -> Result<Arc<ActiveRemoteDesktop>, RuntimeError> {
        self.sessions
            .lock()
            .map_err(|_| RuntimeError::Internal("远程桌面会话锁已损坏".to_owned()))?
            .get(target_id.trim())
            .cloned()
            .ok_or_else(|| RuntimeError::InvalidArgument("远程桌面会话不存在或已关闭".to_owned()))
    }

    fn remove(&self, target_id: &str) -> Result<Option<Arc<ActiveRemoteDesktop>>, RuntimeError> {
        Ok(self
            .sessions
            .lock()
            .map_err(|_| RuntimeError::Internal("远程桌面会话锁已损坏".to_owned()))?
            .remove(target_id.trim()))
    }

    fn contains(&self, target_id: &str) -> bool {
        self.sessions
            .lock()
            .map(|sessions| sessions.contains_key(target_id.trim()))
            .unwrap_or(false)
    }

    fn ids(&self) -> Vec<String> {
        self.sessions
            .lock()
            .map(|sessions| {
                let mut ids = sessions.keys().cloned().collect::<Vec<_>>();
                ids.sort();
                ids
            })
            .unwrap_or_default()
    }

    fn set_read_only(&self, target_id: &str, read_only: bool) -> Result<(), RuntimeError> {
        self.get(target_id)?
            .read_only
            .store(read_only, Ordering::Release);
        Ok(())
    }

    fn writable(&self, target_id: &str) -> Result<Arc<ActiveRemoteDesktop>, RuntimeError> {
        let active = self.get(target_id)?;
        if active.read_only.load(Ordering::Acquire) {
            return Err(RuntimeError::InvalidArgument(
                "当前远程桌面为只读模式，输入与剪贴板发送已阻止".to_owned(),
            ));
        }
        Ok(active)
    }

    pub(crate) fn close_all(&self) {
        let sessions = self
            .sessions
            .lock()
            .map(|mut sessions| {
                sessions
                    .drain()
                    .map(|(_, active)| active)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        drop(sessions);
    }
}

fn active_session(active: &Arc<ActiveRemoteDesktop>) -> Arc<VncDesktopSession> {
    Arc::clone(&active.session)
}

impl NativeRuntime {
    pub fn list_remote_desktop_targets_blocking(
        &self,
    ) -> Result<Vec<RemoteDesktopTargetConfig>, RuntimeError> {
        let codec = self.ai_codec()?;
        let settings = self.settings_blocking()?;
        decode_remote_desktop_targets(&settings, &codec)
    }

    pub async fn list_remote_desktop_targets(
        &self,
    ) -> Result<Vec<RemoteDesktopTargetConfig>, RuntimeError> {
        self.list_remote_desktop_targets_blocking()
    }

    pub fn save_remote_desktop_target_blocking(
        &self,
        config: RemoteDesktopTargetConfig,
    ) -> Result<Vec<RemoteDesktopTargetConfig>, RuntimeError> {
        let mut targets = self.list_remote_desktop_targets_blocking()?;
        let mut config = config.normalized();
        if config.id.trim().is_empty() {
            config.id = unique_remote_desktop_id(&targets);
        }
        config.validate()?;
        if let Some(existing) = targets.iter_mut().find(|target| target.id == config.id) {
            *existing = config;
        } else {
            targets.push(config);
        }
        self.store_remote_desktop_targets(&targets)?;
        Ok(targets)
    }

    pub async fn save_remote_desktop_target(
        &self,
        config: RemoteDesktopTargetConfig,
    ) -> Result<Vec<RemoteDesktopTargetConfig>, RuntimeError> {
        self.save_remote_desktop_target_blocking(config)
    }

    pub fn delete_remote_desktop_target_blocking(
        &self,
        target_id: &str,
    ) -> Result<Vec<RemoteDesktopTargetConfig>, RuntimeError> {
        let target_id = target_id.trim();
        let mut targets = self.list_remote_desktop_targets_blocking()?;
        let before = targets.len();
        targets.retain(|target| target.id != target_id);
        if targets.len() == before {
            return Err(RuntimeError::InvalidArgument(
                "远程桌面目标不存在".to_owned(),
            ));
        }
        self.store_remote_desktop_targets(&targets)?;
        Ok(targets)
    }

    pub async fn delete_remote_desktop_target(
        &self,
        target_id: &str,
    ) -> Result<Vec<RemoteDesktopTargetConfig>, RuntimeError> {
        self.delete_remote_desktop_target_blocking(target_id)
    }

    fn store_remote_desktop_targets(
        &self,
        targets: &[RemoteDesktopTargetConfig],
    ) -> Result<(), RuntimeError> {
        let codec = self.ai_codec()?;
        let empty = targets.is_empty();
        let encoded = if empty {
            String::new()
        } else {
            let json = serde_json::to_string(targets).map_err(|error| {
                RuntimeError::InvalidArgument(format!("无法编码远程桌面配置: {error}"))
            })?;
            codec.encrypt(&json)?
        };
        self.update_settings_blocking(move |settings| {
            if empty {
                settings.extra.remove(REMOTE_DESKTOP_TARGETS_SETTING_KEY);
            } else {
                settings.extra.insert(
                    REMOTE_DESKTOP_TARGETS_SETTING_KEY.to_owned(),
                    serde_json::Value::String(encoded.clone()),
                );
            }
        })?;
        Ok(())
    }

    pub async fn test_remote_desktop_target(
        &self,
        config: &RemoteDesktopTargetConfig,
    ) -> Result<RemoteDesktopTestResult, RuntimeError> {
        config.validate_fields()?;
        let config = config.clone().normalized();
        let password = config.password.clone();
        let (vnc_config, connector) = self
            .prepare_remote_desktop_transport(&config)
            .await
            .map_err(|error| sanitize_runtime_error(error, password.as_deref()))?;
        let cancel = CancellationToken::new();
        let session = match connector {
            Some(connector) => VncSession::connect_via_config(connector, vnc_config, cancel).await,
            None => VncSession::connect(vnc_config, cancel).await,
        }
        .map_err(|error| map_vnc_error(error, password.as_deref()))?;
        let info = session.server_info().clone();
        let result = RemoteDesktopTestResult {
            server_name: info.name,
            width: info.width,
            height: info.height,
            negotiated_version: info.negotiated_version,
        };
        let mut session = session;
        let _ = session.close().await;
        Ok(result)
    }

    pub fn test_remote_desktop_target_blocking(
        &self,
        config: &RemoteDesktopTargetConfig,
    ) -> Result<RemoteDesktopTestResult, RuntimeError> {
        browser_runtime()?.block_on(self.test_remote_desktop_target(config))
    }

    pub async fn open_remote_desktop(
        &self,
        target_id: &str,
    ) -> Result<VncDesktopSnapshot, RuntimeError> {
        let target_id = target_id.trim();
        let target = self
            .list_remote_desktop_targets_blocking()?
            .into_iter()
            .find(|target| target.id == target_id)
            .ok_or_else(|| RuntimeError::InvalidArgument("远程桌面目标不存在".to_owned()))?;
        target.validate()?;
        let password = target.password.clone();
        let (vnc_config, connector) = self
            .prepare_remote_desktop_transport(&target)
            .await
            .map_err(|error| sanitize_runtime_error(error, password.as_deref()))?;
        let mut manager = VncDesktopManager::new(vnc_config)
            .with_reconnect_policy(DEFAULT_RECONNECT_ATTEMPTS, DEFAULT_RECONNECT_DELAY);
        if let Some(connector) = connector {
            manager = manager.with_connector(connector);
        }
        let session = manager
            .start()
            .map_err(|error| map_vnc_error(error, password.as_deref()))?;
        let snapshot = session.snapshot();
        self.remote_desktops()
            .insert(target.id, session, target.read_only)?;
        Ok(snapshot)
    }

    pub fn open_remote_desktop_blocking(
        &self,
        target_id: &str,
    ) -> Result<VncDesktopSnapshot, RuntimeError> {
        browser_runtime()?.block_on(self.open_remote_desktop(target_id))
    }

    pub async fn remote_desktop_snapshot(
        &self,
        target_id: &str,
    ) -> Result<VncDesktopSnapshot, RuntimeError> {
        Ok(self.remote_desktops().get(target_id)?.session.snapshot())
    }

    pub fn remote_desktop_snapshot_blocking(
        &self,
        target_id: &str,
    ) -> Result<VncDesktopSnapshot, RuntimeError> {
        Ok(self.remote_desktops().get(target_id)?.session.snapshot())
    }

    pub async fn subscribe_remote_desktop(
        &self,
        target_id: &str,
    ) -> Result<RemoteDesktopSubscription, RuntimeError> {
        Ok(self.remote_desktops().get(target_id)?.session.subscribe())
    }

    pub fn subscribe_remote_desktop_blocking(
        &self,
        target_id: &str,
    ) -> Result<RemoteDesktopSubscription, RuntimeError> {
        Ok(self.remote_desktops().get(target_id)?.session.subscribe())
    }

    pub fn remote_desktop_session_ids_blocking(&self) -> Vec<String> {
        self.remote_desktops().ids()
    }

    pub fn has_remote_desktop_session_blocking(&self, target_id: &str) -> bool {
        self.remote_desktops().contains(target_id)
    }

    pub async fn remote_desktop_pointer(
        &self,
        target_id: &str,
        event: VncPointerEvent,
    ) -> Result<(), RuntimeError> {
        let active = self.remote_desktops().writable(target_id)?;
        active_session(&active)
            .pointer(event)
            .await
            .map_err(|error| map_vnc_error(error, None))
    }

    pub fn remote_desktop_pointer_blocking(
        &self,
        target_id: &str,
        event: VncPointerEvent,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.remote_desktop_pointer(target_id, event))
    }

    pub async fn remote_desktop_key(
        &self,
        target_id: &str,
        keysym: u32,
        down: bool,
    ) -> Result<(), RuntimeError> {
        if keysym == 0 {
            return Err(RuntimeError::InvalidArgument(
                "VNC keysym 不能为 0".to_owned(),
            ));
        }
        let active = self.remote_desktops().writable(target_id)?;
        active_session(&active)
            .key(keysym, down)
            .await
            .map_err(|error| map_vnc_error(error, None))
    }

    pub fn remote_desktop_key_blocking(
        &self,
        target_id: &str,
        keysym: u32,
        down: bool,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.remote_desktop_key(target_id, keysym, down))
    }

    pub async fn remote_desktop_request_full_update(
        &self,
        target_id: &str,
    ) -> Result<(), RuntimeError> {
        let active = self.remote_desktops().get(target_id)?;
        active_session(&active)
            .request_full_update()
            .await
            .map_err(|error| map_vnc_error(error, None))
    }

    pub fn remote_desktop_request_full_update_blocking(
        &self,
        target_id: &str,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.remote_desktop_request_full_update(target_id))
    }

    pub async fn remote_desktop_request_incremental_update(
        &self,
        target_id: &str,
    ) -> Result<(), RuntimeError> {
        let active = self.remote_desktops().get(target_id)?;
        active_session(&active)
            .request_incremental_update()
            .await
            .map_err(|error| map_vnc_error(error, None))
    }

    pub fn remote_desktop_request_incremental_update_blocking(
        &self,
        target_id: &str,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.remote_desktop_request_incremental_update(target_id))
    }

    pub async fn remote_desktop_reconnect(
        &self,
        target_id: &str,
        max_attempts: Option<u32>,
    ) -> Result<(), RuntimeError> {
        if max_attempts
            .is_some_and(|attempts| attempts == 0 || attempts > MAX_VNC_RECONNECT_ATTEMPTS)
        {
            return Err(RuntimeError::InvalidArgument(format!(
                "重连次数必须在 1–{MAX_VNC_RECONNECT_ATTEMPTS} 之间"
            )));
        }
        let active = self.remote_desktops().get(target_id)?;
        active_session(&active)
            .reconnect(max_attempts)
            .await
            .map_err(|error| map_vnc_error(error, None))
    }

    pub fn remote_desktop_reconnect_blocking(
        &self,
        target_id: &str,
        max_attempts: Option<u32>,
    ) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.remote_desktop_reconnect(target_id, max_attempts))
    }

    pub async fn remote_desktop_disconnect(&self, target_id: &str) -> Result<(), RuntimeError> {
        let active = self.remote_desktops().get(target_id)?;
        active_session(&active)
            .disconnect()
            .await
            .map_err(|error| map_vnc_error(error, None))
    }

    pub fn remote_desktop_disconnect_blocking(&self, target_id: &str) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.remote_desktop_disconnect(target_id))
    }

    pub async fn close_remote_desktop(&self, target_id: &str) -> Result<(), RuntimeError> {
        let active = self.remote_desktops().remove(target_id)?;
        if let Some(active) = active {
            let _ = active.session.disconnect().await;
            drop(active);
        }
        Ok(())
    }

    pub fn close_remote_desktop_blocking(&self, target_id: &str) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.close_remote_desktop(target_id))
    }

    pub fn set_remote_desktop_read_only_blocking(
        &self,
        target_id: &str,
        read_only: bool,
    ) -> Result<(), RuntimeError> {
        self.remote_desktops().set_read_only(target_id, read_only)
    }

    pub async fn send_remote_desktop_clipboard(
        &self,
        target_id: &str,
        text: &str,
    ) -> Result<usize, RuntimeError> {
        let active = self.remote_desktops().writable(target_id)?;
        if text.is_empty() {
            return Err(RuntimeError::InvalidArgument(
                "剪贴板文本为空，无法发送".to_owned(),
            ));
        }
        if text.chars().nth(MAX_CLIPBOARD_SEND_CHARS).is_some() {
            return Err(RuntimeError::InvalidArgument(format!(
                "剪贴板文本过长，最多发送 {MAX_CLIPBOARD_SEND_CHARS} 个字符"
            )));
        }
        let char_count = text.chars().count();
        let encoded = VncCutText::encode(text).map_err(map_clipboard_send_error)?;
        if encoded.len() > MAX_CLIPBOARD_SEND_BYTES {
            return Err(RuntimeError::InvalidArgument(format!(
                "剪贴板文本超过 {MAX_CLIPBOARD_SEND_BYTES} 字节发送上限，未发送"
            )));
        }
        let session = active_session(&active);
        session
            .send_clipboard_encoded(encoded)
            .await
            .map_err(map_clipboard_send_error)?;
        Ok(char_count)
    }

    pub fn send_remote_desktop_clipboard_blocking(
        &self,
        target_id: &str,
        text: &str,
    ) -> Result<usize, RuntimeError> {
        browser_runtime()?.block_on(self.send_remote_desktop_clipboard(target_id, text))
    }

    async fn prepare_remote_desktop_transport(
        &self,
        target: &RemoteDesktopTargetConfig,
    ) -> Result<(VncConfig, Option<Arc<dyn DirectTcpIpConnector>>), RuntimeError> {
        let mut config = VncConfig::new(target.host.trim(), target.port);
        if let Some(password) = target.password.as_deref() {
            config = config.with_password(password);
        }
        config
            .validate()
            .map_err(|error| map_vnc_error(error, target.password.as_deref()))?;
        let Some(node_id) = target.ssh_node_id.as_deref() else {
            return Ok((config, None));
        };
        let machine_id = MachineId::parse(node_id)
            .map_err(|_| RuntimeError::InvalidArgument("SSH 隧道节点 ID 格式无效".to_owned()))?;
        let repository = self.repository()?;
        let machine = repository
            .get(&machine_id)
            .await?
            .ok_or_else(|| RuntimeError::InvalidArgument("SSH 隧道节点不存在".to_owned()))?;
        if machine.status != MachineStatus::Online {
            return Err(RuntimeError::InvalidArgument(
                "SSH 隧道节点离线，请先在机群总览确认在线".to_owned(),
            ));
        }
        let known_hosts = self.paths().data_dir.join("known-hosts");
        let ssh_config =
            build_ssh_config_resolved(repository.as_ref(), &machine, &known_hosts).await?;
        let connection = SshConnection::connect(&ssh_config, CancellationToken::new()).await?;
        Ok((config, Some(Arc::new(connection))))
    }
}

fn decode_remote_desktop_targets(
    settings: &WorkspaceSettings,
    codec: &SecretCodec,
) -> Result<Vec<RemoteDesktopTargetConfig>, RuntimeError> {
    let Some(encoded) = settings.extra.get(REMOTE_DESKTOP_TARGETS_SETTING_KEY) else {
        return Ok(Vec::new());
    };
    let encoded = encoded
        .as_str()
        .ok_or_else(|| RuntimeError::InvalidArgument("远程桌面配置必须是加密字符串".to_owned()))?;
    let json = codec.decrypt(encoded)?;
    let targets: Vec<RemoteDesktopTargetConfig> = serde_json::from_str(&json)
        .map_err(|_| RuntimeError::InvalidArgument("远程桌面配置无法解码".to_owned()))?;
    for target in &targets {
        target.validate()?;
    }
    Ok(targets)
}

fn unique_remote_desktop_id(targets: &[RemoteDesktopTargetConfig]) -> String {
    let base = format!("desktop-{}", now_ms());
    let mut candidate = base.clone();
    let mut suffix = 1_u32;
    while targets.iter().any(|target| target.id == candidate) {
        candidate = format!("{base}-{suffix}");
        suffix = suffix.saturating_add(1);
    }
    candidate
}

fn map_vnc_error(error: VncError, password: Option<&str>) -> RuntimeError {
    let message = sanitize_secret(&error.to_string(), password);
    RuntimeError::Internal(format!("远程桌面连接失败: {message}"))
}

fn map_clipboard_send_error(error: VncError) -> RuntimeError {
    match error {
        VncError::EmptyClipboard => {
            RuntimeError::InvalidArgument("剪贴板文本为空，无法发送".to_owned())
        }
        VncError::UnsupportedClipboardEncoding => RuntimeError::InvalidArgument(
            "剪贴板文本包含 ISO-8859-1 无法表示的字符，未发送".to_owned(),
        ),
        VncError::ClipboardTooLarge => {
            RuntimeError::InvalidArgument("剪贴板文本超过 VNC 协议字节上限，未发送".to_owned())
        }
        VncError::NotConnected | VncError::Closed => {
            RuntimeError::InvalidArgument("远程桌面未连接，无法发送剪贴板".to_owned())
        }
        VncError::Cancelled => RuntimeError::Internal("发送剪贴板已取消".to_owned()),
        VncError::Timeout => RuntimeError::Internal("发送剪贴板超时".to_owned()),
        other => RuntimeError::Internal(format!("发送剪贴板失败: {other}")),
    }
}

fn sanitize_runtime_error(error: RuntimeError, password: Option<&str>) -> RuntimeError {
    let Some(password) = password.filter(|password| !password.is_empty()) else {
        return error;
    };
    match error {
        RuntimeError::InvalidArgument(message) => {
            RuntimeError::InvalidArgument(sanitize_secret(&message, Some(password)))
        }
        RuntimeError::Internal(message) => {
            RuntimeError::Internal(sanitize_secret(&message, Some(password)))
        }
        other => other,
    }
}

fn sanitize_secret(message: &str, secret: Option<&str>) -> String {
    match secret.filter(|secret| !secret.is_empty()) {
        Some(secret) => message.replace(secret, "[REDACTED]"),
        None => message.to_owned(),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use orbit_domain::MachineInput;
    use orbit_transport::{VncDesktopState, VncModifiers};

    use super::*;
    use crate::RuntimePaths;
    use crate::browser::browser_runtime;

    const RFB_VERSION: &[u8; 12] = b"RFB 003.008\n";
    const PIXEL_FORMAT: [u8; 16] = [32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0];

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum MockClientEvent {
        Pointer {
            connection: usize,
            mask: u8,
            x: u16,
            y: u16,
        },
        Key {
            connection: usize,
            down: bool,
            keysym: u32,
        },
        CutText {
            connection: usize,
            bytes: Vec<u8>,
        },
        Request {
            connection: usize,
            incremental: bool,
            width: u16,
            height: u16,
        },
    }

    struct MockVncServer {
        address: SocketAddr,
        stop: Arc<AtomicBool>,
        events: Arc<Mutex<Vec<MockClientEvent>>>,
        handle: Option<JoinHandle<()>>,
    }

    impl MockVncServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock vnc");
            let address = listener.local_addr().expect("mock address");
            let stop = Arc::new(AtomicBool::new(false));
            let events = Arc::new(Mutex::new(Vec::new()));
            let thread_stop = Arc::clone(&stop);
            let thread_events = Arc::clone(&events);
            let handle = std::thread::spawn(move || {
                for connection in 1..=3_usize {
                    if thread_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok((stream, _)) = listener.accept() else {
                        break;
                    };
                    if thread_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let _ = handle_mock_vnc_connection(
                        stream,
                        connection,
                        &thread_stop,
                        &thread_events,
                    );
                }
            });
            Self {
                address,
                stop,
                events,
                handle: Some(handle),
            }
        }

        fn events(&self) -> Vec<MockClientEvent> {
            self.events.lock().expect("events").clone()
        }
    }

    impl Drop for MockVncServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = TcpStream::connect(self.address);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn handle_mock_vnc_connection(
        mut stream: TcpStream,
        connection: usize,
        stop: &AtomicBool,
        events: &Arc<Mutex<Vec<MockClientEvent>>>,
    ) -> std::io::Result<()> {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(150)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        handshake_none(&mut stream, 2, 1, "runtime-vnc")?;
        if connection == 2 {
            stream.write_all(&[2])?;
            let clipboard = b"clipboard caf\xe9";
            stream.write_all(&[3, 0, 0, 0])?;
            stream.write_all(&(clipboard.len() as u32).to_be_bytes())?;
            stream.write_all(clipboard)?;
            stream.write_all(&raw_update())?;
        } else if connection == 3 {
            stream.write_all(&raw_update())?;
        }
        parse_client_events(&mut stream, connection, stop, events)
    }

    fn handshake_none(
        stream: &mut TcpStream,
        width: u16,
        height: u16,
        name: &str,
    ) -> std::io::Result<()> {
        stream.write_all(RFB_VERSION)?;
        let mut client_version = [0_u8; 12];
        stream.read_exact(&mut client_version)?;
        assert_eq!(&client_version, RFB_VERSION);
        stream.write_all(&[1, 1])?;
        let mut selected = [0_u8; 1];
        stream.read_exact(&mut selected)?;
        assert_eq!(selected[0], 1);
        stream.write_all(&0_u32.to_be_bytes())?;
        let mut shared = [0_u8; 1];
        stream.read_exact(&mut shared)?;
        assert_eq!(shared[0], 1);
        let mut init = Vec::new();
        init.extend_from_slice(&width.to_be_bytes());
        init.extend_from_slice(&height.to_be_bytes());
        init.extend_from_slice(&PIXEL_FORMAT);
        init.extend_from_slice(&(name.len() as u32).to_be_bytes());
        init.extend_from_slice(name.as_bytes());
        stream.write_all(&init)?;
        let mut settings = [0_u8; 58];
        stream.read_exact(&mut settings)?;
        assert_eq!(&settings[48..50], &[3, 0]);
        Ok(())
    }

    fn raw_update() -> Vec<u8> {
        let mut update = vec![0, 0, 0, 1];
        update.extend_from_slice(&0_u16.to_be_bytes());
        update.extend_from_slice(&0_u16.to_be_bytes());
        update.extend_from_slice(&2_u16.to_be_bytes());
        update.extend_from_slice(&1_u16.to_be_bytes());
        update.extend_from_slice(&0_i32.to_be_bytes());
        update.extend_from_slice(&[0, 0, 255, 0, 0, 255, 0, 0]);
        update
    }

    fn parse_client_events(
        stream: &mut TcpStream,
        connection: usize,
        stop: &AtomicBool,
        events: &Arc<Mutex<Vec<MockClientEvent>>>,
    ) -> std::io::Result<()> {
        while !stop.load(Ordering::Relaxed) {
            let mut kind = [0_u8; 1];
            match stream.read(&mut kind) {
                Ok(0) => return Ok(()),
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            }
            match kind[0] {
                2 => {
                    let mut header = [0_u8; 3];
                    stream.read_exact(&mut header)?;
                    let count = usize::from(u16::from_be_bytes([header[1], header[2]]));
                    let mut encodings = vec![0_u8; count * 4];
                    stream.read_exact(&mut encodings)?;
                }
                3 => {
                    let mut body = [0_u8; 9];
                    stream.read_exact(&mut body)?;
                    events
                        .lock()
                        .expect("events")
                        .push(MockClientEvent::Request {
                            connection,
                            incremental: body[0] != 0,
                            width: u16::from_be_bytes([body[4], body[5]]),
                            height: u16::from_be_bytes([body[6], body[7]]),
                        });
                }
                4 => {
                    let mut body = [0_u8; 7];
                    stream.read_exact(&mut body)?;
                    events.lock().expect("events").push(MockClientEvent::Key {
                        connection,
                        down: body[0] != 0,
                        keysym: u32::from_be_bytes([body[3], body[4], body[5], body[6]]),
                    });
                }
                5 => {
                    let mut body = [0_u8; 5];
                    stream.read_exact(&mut body)?;
                    events
                        .lock()
                        .expect("events")
                        .push(MockClientEvent::Pointer {
                            connection,
                            mask: body[0],
                            x: u16::from_be_bytes([body[1], body[2]]),
                            y: u16::from_be_bytes([body[3], body[4]]),
                        });
                }
                6 => {
                    let mut header = [0_u8; 7];
                    stream.read_exact(&mut header)?;
                    let length =
                        u32::from_be_bytes([header[3], header[4], header[5], header[6]]) as usize;
                    let mut text = vec![0_u8; length];
                    stream.read_exact(&mut text)?;
                    events
                        .lock()
                        .expect("events")
                        .push(MockClientEvent::CutText {
                            connection,
                            bytes: text,
                        });
                }
                0 => {
                    let mut body = [0_u8; 19];
                    stream.read_exact(&mut body)?;
                }
                _ => return Ok(()),
            }
        }
        Ok(())
    }

    fn wait_for(timeout: Duration, mut condition: impl FnMut() -> bool, message: &str) {
        let deadline = Instant::now() + timeout;
        loop {
            if condition() {
                return;
            }
            assert!(Instant::now() < deadline, "{message}");
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn target_with_password(port: u16) -> RemoteDesktopTargetConfig {
        RemoteDesktopTargetConfig {
            name: "VNC Lifecycle".to_owned(),
            host: "127.0.0.1".to_owned(),
            port,
            password: Some("vnc-secret-password".to_owned()),
            ssh_node_id: None,
            read_only: false,
            fit_to_window: true,
            scale_percent: 100,
            ..RemoteDesktopTargetConfig::default()
        }
    }

    #[test]
    fn remote_desktop_targets_are_encrypted_validated_and_crud_roundtrips() {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let mut config = target_with_password(5901);
        config.name = "Encrypted Desktop".to_owned();
        config.host = "vnc.internal.example".to_owned();
        config.ssh_node_id = Some("edge-gateway-01".to_owned());
        config.read_only = true;
        config.fit_to_window = false;
        config.scale_percent = 125;
        let saved = runtime
            .save_remote_desktop_target_blocking(config)
            .expect("save target");
        assert_eq!(saved.len(), 1);
        let first = saved[0].clone();
        assert!(first.id.starts_with("desktop-"));
        assert_eq!(first.ssh_node_id.as_deref(), Some("edge-gateway-01"));
        assert!(first.read_only);
        assert!(!first.fit_to_window);
        assert_eq!(first.scale_percent, 125);

        let settings = runtime.settings_blocking().expect("settings");
        let encoded = settings
            .extra
            .get(REMOTE_DESKTOP_TARGETS_SETTING_KEY)
            .and_then(serde_json::Value::as_str)
            .expect("encrypted desktop targets");
        assert!(encoded.len() > 100);
        assert!(!encoded.contains("Encrypted Desktop"));
        assert!(!encoded.contains("vnc.internal.example"));
        assert!(!encoded.contains("vnc-secret-password"));
        assert!(!encoded.contains("edge-gateway-01"));

        let loaded = runtime
            .list_remote_desktop_targets_blocking()
            .expect("load targets");
        assert_eq!(loaded, vec![first.clone()]);
        let debug = format!("{:?}", loaded[0]);
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("vnc-secret-password"));

        let mut second = target_with_password(5902);
        second.name = "Second Desktop".to_owned();
        second.password = None;
        let two = runtime
            .save_remote_desktop_target_blocking(second)
            .expect("save second");
        assert_eq!(two.len(), 2);
        assert_ne!(two[0].id, two[1].id);

        let mut edited = first.clone();
        edited.password = None;
        edited.read_only = false;
        edited.scale_percent = 80;
        let edited_list = runtime
            .save_remote_desktop_target_blocking(edited.clone())
            .expect("edit target");
        assert_eq!(
            edited_list
                .iter()
                .find(|target| target.id == edited.id)
                .expect("edited"),
            &edited
        );

        for invalid in [
            RemoteDesktopTargetConfig {
                id: "bad id".to_owned(),
                ..edited.clone()
            },
            RemoteDesktopTargetConfig {
                host: "bad host".to_owned(),
                ..edited.clone()
            },
            RemoteDesktopTargetConfig {
                port: 0,
                ..edited.clone()
            },
            RemoteDesktopTargetConfig {
                password: Some("line\nbreak".to_owned()),
                ..edited.clone()
            },
            RemoteDesktopTargetConfig {
                scale_percent: 10,
                ..edited.clone()
            },
        ] {
            let error = runtime
                .save_remote_desktop_target_blocking(invalid.clone())
                .expect_err("invalid target");
            assert_eq!(error.code(), "INVALID_ARGUMENT");
            assert!(!error.to_string().contains("vnc-secret-password"));
        }

        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("Offline Tunnel Node".to_owned()),
                host: Some("192.0.2.50".to_owned()),
                port: Some(22),
                user: Some("ops".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(orbit_domain::SecretString::from("node-secret")),
                ..MachineInput::default()
            })
            .expect("create offline node");
        let tunnel_target = runtime
            .save_remote_desktop_target_blocking(RemoteDesktopTargetConfig {
                id: String::new(),
                name: "Offline Tunnel Desktop".to_owned(),
                host: "192.0.2.60".to_owned(),
                port: 5900,
                ssh_node_id: Some(node.id.to_string()),
                ..RemoteDesktopTargetConfig::default()
            })
            .expect("save tunnel target");
        let tunnel_config = tunnel_target
            .iter()
            .find(|target| target.name == "Offline Tunnel Desktop")
            .expect("tunnel config");
        let offline_error = runtime
            .test_remote_desktop_target_blocking(tunnel_config)
            .expect_err("offline SSH node");
        assert_eq!(offline_error.code(), "INVALID_ARGUMENT");
        assert!(offline_error.to_string().contains("离线"));

        let remaining = runtime
            .delete_remote_desktop_target_blocking(&edited.id)
            .expect("delete target");
        assert_eq!(remaining.len(), 2);
        assert_eq!(
            runtime
                .delete_remote_desktop_target_blocking(&edited.id)
                .expect_err("missing target")
                .code(),
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn remote_desktop_lifecycle_streams_frames_input_events_and_clipboard() {
        let server = MockVncServer::start();
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime =
            NativeRuntime::open(RuntimePaths::for_data_dir(temp.path())).expect("runtime");
        let target = runtime
            .save_remote_desktop_target_blocking(target_with_password(server.address.port()))
            .expect("save target")
            .remove(0);

        let test_result = runtime
            .test_remote_desktop_target_blocking(&target)
            .expect("connection test");
        assert_eq!(test_result.server_name, "runtime-vnc");
        assert_eq!((test_result.width, test_result.height), (2, 1));

        let initial = runtime
            .open_remote_desktop_blocking(&target.id)
            .expect("open desktop");
        assert!(matches!(
            initial.state,
            VncDesktopState::Connecting | VncDesktopState::Connected
        ));
        assert!(
            runtime
                .remote_desktop_session_ids_blocking()
                .contains(&target.id)
        );
        let mut subscription = runtime
            .subscribe_remote_desktop_blocking(&target.id)
            .expect("subscribe");
        let connected = browser_runtime().expect("browser runtime").block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let snapshot = subscription.borrow_and_update().clone();
                    if snapshot.state.is_connected()
                        && snapshot.framebuffer.is_some()
                        && snapshot.cut_text.is_some()
                    {
                        break snapshot;
                    }
                    subscription.changed().await.expect("state event");
                }
            })
            .await
            .expect("desktop connected event timeout")
        });
        assert_eq!(
            connected.framebuffer.as_ref().unwrap().rgba(),
            &[255, 0, 0, 255, 0, 255, 0, 255]
        );
        assert_eq!(connected.cut_text.as_deref(), Some("clipboard café"));
        assert_eq!(connected.bell_count, 1);
        assert_eq!(connected.frame_size, Some((2, 1)));

        runtime
            .remote_desktop_pointer_blocking(
                &target.id,
                VncPointerEvent {
                    x: 1,
                    y: 0,
                    button_mask: 1,
                    modifiers: VncModifiers::CONTROL,
                },
            )
            .expect("pointer down");
        runtime
            .remote_desktop_pointer_blocking(
                &target.id,
                VncPointerEvent {
                    x: 1,
                    y: 0,
                    button_mask: 0,
                    modifiers: VncModifiers::NONE,
                },
            )
            .expect("pointer up");
        runtime
            .remote_desktop_key_blocking(&target.id, 0xffc2, true)
            .expect("key down");
        runtime
            .remote_desktop_key_blocking(&target.id, 0xffc2, false)
            .expect("key up");
        runtime
            .remote_desktop_request_full_update_blocking(&target.id)
            .expect("full update");
        assert_eq!(
            runtime
                .send_remote_desktop_clipboard_blocking(&target.id, "café\n")
                .expect("send clipboard"),
            5
        );

        wait_for(
            Duration::from_secs(4),
            || {
                let events = server.events();
                events.iter().any(|event| {
                    matches!(
                        event,
                        MockClientEvent::Pointer {
                            connection: 2,
                            mask: 1,
                            x: 1,
                            y: 0
                        }
                    )
                }) && events.iter().any(|event| {
                    matches!(
                        event,
                        MockClientEvent::Request {
                            connection: 2,
                            incremental: false,
                            ..
                        }
                    )
                }) && events.iter().any(|event| {
                    matches!(
                        event,
                        MockClientEvent::CutText {
                            connection: 2,
                            bytes
                        }
                        if bytes.as_slice() == b"caf\xe9\n"
                    )
                })
            },
            "client input events were not received by mock VNC",
        );
        let events = server.events();
        for keysym in [0xffc2_u32, 0xffe3] {
            assert!(
                events.iter().any(|event| {
                    matches!(
                        event,
                        MockClientEvent::Key {
                            connection: 2,
                            down: true,
                            keysym: actual
                        } if *actual == keysym
                    )
                }),
                "missing key keysym {keysym:#x}"
            );
        }
        for keysym in [72_u32, 105, 0xff0d] {
            assert!(
                !events.iter().any(|event| {
                    matches!(
                        event,
                        MockClientEvent::Key {
                            connection: 2,
                            keysym: actual,
                            ..
                        } if *actual == keysym
                    )
                }),
                "clipboard must not be typed as keysym {keysym:#x}"
            );
        }
        assert!(events.iter().any(|event| {
            matches!(
                event,
                MockClientEvent::Key {
                    connection: 2,
                    down: true,
                    keysym: 0xffe3
                }
            )
        }));
        assert!(events.iter().any(|event| {
            matches!(
                event,
                MockClientEvent::Key {
                    connection: 2,
                    down: false,
                    keysym: 0xffe3
                }
            )
        }));

        runtime
            .set_remote_desktop_read_only_blocking(&target.id, true)
            .expect("set read-only");
        let readonly_error = runtime
            .remote_desktop_pointer_blocking(&target.id, VncPointerEvent::default())
            .expect_err("read-only input");
        assert!(readonly_error.to_string().contains("只读"));
        let readonly_clipboard = runtime
            .send_remote_desktop_clipboard_blocking(&target.id, "blocked")
            .expect_err("read-only clipboard");
        assert!(readonly_clipboard.to_string().contains("只读"));
        runtime
            .set_remote_desktop_read_only_blocking(&target.id, false)
            .expect("clear read-only");
        assert_eq!(
            runtime
                .send_remote_desktop_clipboard_blocking(&target.id, "")
                .expect_err("empty clipboard")
                .code(),
            "INVALID_ARGUMENT"
        );
        let unsupported = "private-秘密-✓";
        let unsupported_error = runtime
            .send_remote_desktop_clipboard_blocking(&target.id, unsupported)
            .expect_err("unsupported clipboard encoding");
        assert_eq!(unsupported_error.code(), "INVALID_ARGUMENT");
        let unsupported_message = unsupported_error.to_string();
        assert!(
            unsupported_message.contains("ISO-8859-1"),
            "{unsupported_message}"
        );
        assert!(
            !unsupported_message.contains("private"),
            "{unsupported_message}"
        );
        assert!(
            !unsupported_message.contains("秘密"),
            "{unsupported_message}"
        );
        assert!(!unsupported_message.contains('✓'), "{unsupported_message}");
        let oversized = "a".repeat(MAX_CLIPBOARD_SEND_CHARS + 1);
        let oversized_error = runtime
            .send_remote_desktop_clipboard_blocking(&target.id, &oversized)
            .expect_err("oversized clipboard");
        assert_eq!(oversized_error.code(), "INVALID_ARGUMENT");
        assert!(
            oversized_error
                .to_string()
                .contains(&MAX_CLIPBOARD_SEND_CHARS.to_string())
        );
        let events = server.events();
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, MockClientEvent::CutText { .. }))
                .count(),
            1,
            "rejected clipboard text must not be sent"
        );

        runtime
            .remote_desktop_disconnect_blocking(&target.id)
            .expect("disconnect");
        wait_for(
            Duration::from_secs(4),
            || {
                runtime
                    .remote_desktop_snapshot_blocking(&target.id)
                    .is_ok_and(|snapshot| snapshot.state == VncDesktopState::Disconnected)
            },
            "desktop did not enter disconnected state",
        );
        let disconnected_clipboard = runtime
            .send_remote_desktop_clipboard_blocking(&target.id, "late")
            .expect_err("disconnected clipboard");
        assert_eq!(disconnected_clipboard.code(), "INVALID_ARGUMENT");
        assert!(disconnected_clipboard.to_string().contains("未连接"));
        runtime
            .remote_desktop_reconnect_blocking(&target.id, Some(2))
            .expect("reconnect");
        wait_for(
            Duration::from_secs(5),
            || {
                runtime
                    .remote_desktop_snapshot_blocking(&target.id)
                    .is_ok_and(|snapshot| {
                        snapshot.state.is_connected() && snapshot.reconnect_count >= 1
                    })
            },
            "desktop did not reconnect",
        );
        let reconnected = runtime
            .remote_desktop_snapshot_blocking(&target.id)
            .expect("reconnected snapshot");
        assert!(reconnected.reconnect_count >= 1);
        wait_for(
            Duration::from_secs(4),
            || {
                server
                    .events()
                    .iter()
                    .any(|event| matches!(event, MockClientEvent::Request { connection: 3, .. }))
            },
            "reconnected VNC client did not request framebuffer updates",
        );
        assert!(
            server
                .events()
                .iter()
                .any(|event| { matches!(event, MockClientEvent::Request { connection: 3, .. }) })
        );

        runtime
            .close_remote_desktop_blocking(&target.id)
            .expect("close desktop");
        assert!(!runtime.has_remote_desktop_session_blocking(&target.id));
        assert_eq!(
            runtime
                .remote_desktop_snapshot_blocking(&target.id)
                .expect_err("closed session")
                .code(),
            "INVALID_ARGUMENT"
        );
    }
}

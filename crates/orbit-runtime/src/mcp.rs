use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::{self, Write as _};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use orbit_core::ports::NodeRepository as _;
use orbit_domain::{Machine, MachineId, MachineStatus, WorkspaceSettings};
use orbit_mcp::{
    FileReadRequest, FileWriteRequest, ForwardCreateRequest, ForwardIdRequest, ForwardListRequest,
    ForwardMode, ListHostsRequest, ListSessionsRequest, LocalProxyRequest, McpAccessLevel,
    McpAuditEvent, McpAuditSink, McpAuthorizationRequest, McpAuthorizer, McpBackend,
    McpBackendError, McpHttpConfig, McpHttpServer, McpProcessor, McpRisk, McpServerConfig,
    TerminalPollRequest, TerminalStartRequest, TerminalStopRequest, serve_standard_stdio,
};
use orbit_storage::{SecretCodec, SqliteWorkspace};
use orbit_transport::{
    DirectTcpIpConnector, LocalProxyConfig, LocalProxyServer, SftpClient, SftpFileStat, SshConfig,
    SshConnection, TcpTarget, TransportError,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use crate::browser::{browser_runtime, build_ssh_config_resolved};
use crate::error::RuntimeError;
use crate::forward::PortForwardManager;
use crate::{NativeRuntime, RuntimePaths};

const MCP_CONFIG_SETTING_KEY: &str = "mcp.configEnc";
const MAX_TOKEN_BYTES: usize = 256;
const MIN_TOKEN_BYTES: usize = 16;
const MAX_ALLOWED_HOSTS: usize = 256;
const MAX_AUDIT_EVENTS: usize = 100;
const MAX_CONCURRENT_TASKS: usize = 8;
const MAX_TASK_HISTORY: usize = 64;
const MAX_TASK_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_TASK_POLL_BYTES: usize = 1024 * 1024;
const MAX_MCP_FILE_BYTES: usize = 1024 * 1024;
const MAX_FORWARD_RULES: usize = 64;
const MAX_LOCAL_PROXIES: usize = 16;
const MCP_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct McpRuntimeConfig {
    pub enabled: bool,
    pub access_level: McpAccessLevel,
    pub port: u16,
    pub token: String,
    pub allowed_host_ids: Vec<String>,
    pub audit: Vec<McpAuditEvent>,
}

impl Default for McpRuntimeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            access_level: McpAccessLevel::Observe,
            port: 0,
            token: String::new(),
            allowed_host_ids: Vec::new(),
            audit: Vec::new(),
        }
    }
}

impl fmt::Debug for McpRuntimeConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("McpRuntimeConfig")
            .field("enabled", &self.enabled)
            .field("access_level", &self.access_level)
            .field("port", &self.port)
            .field("token", &(!self.token.is_empty()).then_some("[REDACTED]"))
            .field("allowed_host_ids", &self.allowed_host_ids)
            .field("audit_events", &self.audit.len())
            .finish()
    }
}

impl McpRuntimeConfig {
    pub fn validate(&self) -> Result<(), RuntimeError> {
        if self.token.len() < MIN_TOKEN_BYTES
            || self.token.len() > MAX_TOKEN_BYTES
            || self
                .token
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(RuntimeError::InvalidArgument(
                "MCP Bearer Token 必须是 16–256 个非空白字符".to_owned(),
            ));
        }
        if self.allowed_host_ids.len() > MAX_ALLOWED_HOSTS {
            return Err(RuntimeError::InvalidArgument(format!(
                "MCP 授权主机不能超过 {MAX_ALLOWED_HOSTS} 个"
            )));
        }
        for host_id in &self.allowed_host_ids {
            validate_host_id(host_id)?;
        }
        if self.audit.len() > MAX_AUDIT_EVENTS {
            return Err(RuntimeError::InvalidArgument(format!(
                "MCP 审计记录不能超过 {MAX_AUDIT_EVENTS} 条"
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct McpRuntimeStatus {
    pub config: McpRuntimeConfig,
    pub running: bool,
    pub local_addr: Option<SocketAddr>,
    pub active_tasks: usize,
    pub active_forwards: usize,
    pub active_proxies: usize,
    pub last_error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct McpRuntimeContext {
    pub(crate) paths: RuntimePaths,
    pub(crate) repository: Arc<SqliteWorkspace>,
    pub(crate) port_forwards: Arc<PortForwardManager>,
}

pub fn generate_mcp_token() -> Result<String, RuntimeError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| RuntimeError::Internal(format!("无法生成 MCP Token: {error}")))?;
    let mut token = String::with_capacity(6 + bytes.len() * 2);
    token.push_str("odmcp_");
    for byte in bytes {
        let _ = write!(&mut token, "{byte:02x}");
    }
    Ok(token)
}

struct McpTask {
    host_id: String,
    output: String,
    running: bool,
    cancelled: bool,
    exit_code: Option<i32>,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
    truncated: bool,
    cancel: CancellationToken,
    handle: Option<JoinHandle<()>>,
}

#[derive(Clone)]
struct McpForwardRule {
    id: String,
    host_id: String,
    name: String,
    mode: ForwardMode,
    listen_host: String,
    listen_port: u16,
    target_host: String,
    target_port: u16,
    running: bool,
    runtime_forward_id: Option<u64>,
}

struct McpProxyEntry {
    server: Arc<LocalProxyServer>,
    connector: Arc<dyn DirectTcpIpConnector>,
    remote_port: u16,
}

struct McpShared {
    allowed_host_ids: Mutex<Vec<String>>,
    audit: Mutex<Vec<McpAuditEvent>>,
    tasks: Mutex<HashMap<String, McpTask>>,
    forwards: Mutex<BTreeMap<String, McpForwardRule>>,
    proxies: Mutex<HashMap<String, McpProxyEntry>>,
    next_task_id: AtomicU64,
    next_forward_id: AtomicU64,
    last_server_error: Mutex<Option<String>>,
}

impl McpShared {
    fn new() -> Self {
        Self {
            allowed_host_ids: Mutex::new(Vec::new()),
            audit: Mutex::new(Vec::new()),
            tasks: Mutex::new(HashMap::new()),
            forwards: Mutex::new(BTreeMap::new()),
            proxies: Mutex::new(HashMap::new()),
            next_task_id: AtomicU64::new(1),
            next_forward_id: AtomicU64::new(1),
            last_server_error: Mutex::new(None),
        }
    }

    fn configure(&self, config: &McpRuntimeConfig) {
        if let Ok(mut allowed) = self.allowed_host_ids.lock() {
            *allowed = config.allowed_host_ids.clone();
        }
        if let Ok(mut audit) = self.audit.lock() {
            if audit.is_empty() {
                *audit = config.audit.clone();
            }
            truncate_audit(&mut audit);
        }
        if let Ok(mut error) = self.last_server_error.lock() {
            *error = None;
        }
    }

    fn allowed_hosts(&self) -> Vec<String> {
        self.allowed_host_ids
            .lock()
            .map(|allowed| allowed.clone())
            .unwrap_or_default()
    }

    fn is_host_allowed(&self, host_id: &str) -> bool {
        self.allowed_host_ids
            .lock()
            .is_ok_and(|allowed| allowed.iter().any(|allowed| allowed == host_id))
    }

    fn audit_snapshot(&self) -> Vec<McpAuditEvent> {
        self.audit
            .lock()
            .map(|audit| audit.clone())
            .unwrap_or_default()
    }

    fn merged_audit(&self, stored: &[McpAuditEvent]) -> Vec<McpAuditEvent> {
        let shared = self.audit_snapshot();
        if shared.is_empty() {
            stored.to_vec()
        } else {
            shared
        }
    }

    fn record_audit(&self, event: McpAuditEvent) {
        if let Ok(mut audit) = self.audit.lock() {
            audit.push(event);
            truncate_audit(&mut audit);
        }
    }

    fn active_task_count(&self) -> usize {
        self.tasks
            .lock()
            .map(|tasks| tasks.values().filter(|task| task.running).count())
            .unwrap_or(0)
    }

    fn active_forward_count(&self) -> usize {
        self.forwards
            .lock()
            .map(|forwards| forwards.values().filter(|forward| forward.running).count())
            .unwrap_or(0)
    }

    fn active_proxy_count(&self) -> usize {
        self.proxies
            .lock()
            .map(|proxies| {
                proxies
                    .values()
                    .filter(|proxy| !proxy.server.is_closed())
                    .count()
            })
            .unwrap_or(0)
    }

    fn take_tasks(&self) -> Vec<McpTask> {
        self.tasks
            .lock()
            .map(|mut tasks| tasks.drain().map(|(_, task)| task).collect())
            .unwrap_or_default()
    }

    fn take_forwards(&self) -> Vec<McpForwardRule> {
        self.forwards
            .lock()
            .map(|mut forwards| {
                let taken = std::mem::take(&mut *forwards);
                taken.into_values().collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    fn take_proxies(&self) -> Vec<McpProxyEntry> {
        self.proxies
            .lock()
            .map(|mut proxies| proxies.drain().map(|(_, proxy)| proxy).collect())
            .unwrap_or_default()
    }

    fn cancel_tasks_sync(&self) {
        for task in self.take_tasks() {
            task.cancel.cancel();
            if let Some(handle) = task.handle {
                handle.abort();
            }
        }
    }
}

pub(crate) struct McpService {
    shared: Arc<McpShared>,
    lifecycle: tokio::sync::Mutex<()>,
    running: Mutex<Option<McpRunningServer>>,
}

struct McpRunningServer {
    local_addr: SocketAddr,
    cancel: CancellationToken,
    task: JoinHandle<()>,
    backend: Arc<RuntimeMcpBackend>,
}

impl McpService {
    pub(crate) fn new() -> Self {
        Self {
            shared: Arc::new(McpShared::new()),
            lifecycle: tokio::sync::Mutex::new(()),
            running: Mutex::new(None),
        }
    }

    fn is_running(&self) -> bool {
        self.running
            .lock()
            .ok()
            .and_then(|running| running.as_ref().map(|running| !running.task.is_finished()))
            .unwrap_or(false)
    }

    pub(crate) fn cancel_for_lock(&self) {
        let running = self
            .running
            .lock()
            .ok()
            .and_then(|mut running| running.take());
        if let Some(running) = running {
            running.cancel.cancel();
            running.backend.cancel_sync();
        }
        self.shared.cancel_tasks_sync();
    }
}

impl Drop for McpService {
    fn drop(&mut self) {
        self.cancel_for_lock();
    }
}

struct RuntimeMcpAuditSink {
    shared: Arc<McpShared>,
}

#[async_trait]
impl McpAuditSink for RuntimeMcpAuditSink {
    async fn record(&self, event: McpAuditEvent) {
        self.shared.record_audit(event);
    }
}

struct RuntimeMcpAskAuthorizer;

#[async_trait]
impl McpAuthorizer for RuntimeMcpAskAuthorizer {
    async fn authorize(&self, request: &McpAuthorizationRequest) -> Result<bool, McpBackendError> {
        Ok(request.risk == McpRisk::ReadOnly)
    }
}

struct RuntimeMcpBackend {
    context: McpRuntimeContext,
    shared: Arc<McpShared>,
}

impl RuntimeMcpBackend {
    fn new(context: McpRuntimeContext, shared: Arc<McpShared>) -> Self {
        Self { context, shared }
    }

    fn cancel_sync(&self) {
        self.shared.cancel_tasks_sync();
    }

    async fn authorized_machine(&self, host_id: &str) -> Result<Machine, McpBackendError> {
        validate_host_id(host_id)
            .map_err(|_| McpBackendError::invalid_argument("host_id is invalid"))?;
        if !self.shared.is_host_allowed(host_id) {
            return Err(McpBackendError::new(
                "HOST_NOT_AUTHORIZED",
                "host is not authorized by the MCP allowlist",
            ));
        }
        let machine_id = MachineId::parse(host_id)
            .map_err(|_| McpBackendError::invalid_argument("host_id is invalid"))?;
        self.context
            .repository
            .get(&machine_id)
            .await
            .map_err(map_repository_error)?
            .ok_or_else(|| McpBackendError::not_found("host"))
    }

    async fn ensure_host_online(&self, host_id: &str) -> Result<Machine, McpBackendError> {
        let machine = self.authorized_machine(host_id).await?;
        if machine.status == MachineStatus::Offline {
            return Err(McpBackendError::new("HOST_OFFLINE", "host is offline"));
        }
        Ok(machine)
    }

    async fn resolve_ssh_config(&self, machine: &Machine) -> Result<SshConfig, McpBackendError> {
        let known_hosts = self.context.paths.data_dir.join("known-hosts");
        build_ssh_config_resolved(self.context.repository.as_ref(), machine, &known_hosts)
            .await
            .map_err(map_transport_error)
    }

    async fn open_sftp(
        &self,
        machine: &Machine,
        cancel: CancellationToken,
    ) -> Result<(SshConnection, SftpClient), McpBackendError> {
        let config = self.resolve_ssh_config(machine).await?;
        let connection = SshConnection::connect(&config, cancel.clone())
            .await
            .map_err(map_transport_error)?;
        match connection.open_sftp(cancel).await {
            Ok(client) => Ok((connection, client)),
            Err(error) => {
                let _ = connection.close().await;
                Err(map_transport_error(error))
            }
        }
    }
}

#[async_trait]
impl McpBackend for RuntimeMcpBackend {
    async fn list_hosts(&self, request: ListHostsRequest) -> Result<Value, McpBackendError> {
        let allowed = self.shared.allowed_hosts();
        let allowed = allowed.into_iter().collect::<HashSet<_>>();
        let machines = self
            .context
            .repository
            .list()
            .await
            .map_err(map_repository_error)?;
        let hosts = machines
            .into_iter()
            .filter(|machine| allowed.contains(machine.id.as_str()))
            .filter(|machine| match request.group.as_deref() {
                None => true,
                Some("") => machine.group_id.is_empty(),
                Some(group) => {
                    machine.group_id == group
                        || machine
                            .group_id
                            .strip_prefix(group)
                            .is_some_and(|suffix| suffix.starts_with('/'))
                }
            })
            .map(|machine| {
                json!({
                    "id": machine.id.as_str(),
                    "name": if machine.name.trim().is_empty() { &machine.host } else { &machine.name },
                    "address": machine.host,
                    "host": machine.host,
                    "port": machine.port,
                    "group": machine.group_id,
                    "status": machine_status_name(machine.status),
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({ "hosts": hosts }))
    }

    async fn list_sessions(&self, request: ListSessionsRequest) -> Result<Value, McpBackendError> {
        if let Some(host_id) = request.host_id.as_deref() {
            self.authorized_machine(host_id).await?;
        }
        let allowed = self
            .shared
            .allowed_hosts()
            .into_iter()
            .collect::<HashSet<_>>();
        let tasks = self
            .shared
            .tasks
            .lock()
            .map_err(|_| McpBackendError::new("INTERNAL", "task lock failed"))?;
        let mut sessions = tasks
            .iter()
            .filter(|(_, task)| {
                allowed.contains(&task.host_id)
                    && request
                        .host_id
                        .as_deref()
                        .is_none_or(|host_id| task.host_id == host_id)
            })
            .map(|(task_id, task)| {
                json!({
                    "session_id": task_id,
                    "task_id": task_id,
                    "host_id": task.host_id,
                    "status": if task.running { "running" } else if task.cancelled { "stopped" } else { "exited" },
                    "exit_code": task.exit_code,
                    "started_at_ms": task.started_at_ms,
                    "finished_at_ms": task.finished_at_ms,
                    "output_bytes": task.output.len(),
                    "truncated": task.truncated,
                })
            })
            .collect::<Vec<_>>();
        sessions.sort_by(|left, right| {
            left["session_id"]
                .as_str()
                .cmp(&right["session_id"].as_str())
        });
        Ok(json!({ "sessions": sessions }))
    }

    async fn terminal_start(
        &self,
        request: TerminalStartRequest,
    ) -> Result<Value, McpBackendError> {
        let machine = self.ensure_host_online(&request.host_id).await?;
        let host_id = machine.id.as_str().to_owned();
        let command = request.command.trim();
        if command.is_empty() || command.len() > 64 * 1024 || command.contains('\0') {
            return Err(McpBackendError::invalid_argument("command is invalid"));
        }
        let command = if let Some(cwd) = request.cwd.as_deref() {
            validate_shell_cwd(cwd)?;
            format!("cd -- {} && {}", shell_quote(cwd), command)
        } else {
            command.to_owned()
        };
        let task_id = format!(
            "mcp-task-{}",
            self.shared.next_task_id.fetch_add(1, Ordering::Relaxed)
        );
        let cancel = CancellationToken::new();
        {
            let mut tasks = self
                .shared
                .tasks
                .lock()
                .map_err(|_| McpBackendError::new("INTERNAL", "task lock failed"))?;
            if tasks.values().filter(|task| task.running).count() >= MAX_CONCURRENT_TASKS {
                return Err(McpBackendError::new(
                    "TASK_LIMIT",
                    format!("at most {MAX_CONCURRENT_TASKS} terminal tasks may run concurrently"),
                ));
            }
            if tasks.len() >= MAX_TASK_HISTORY {
                let mut finished = tasks
                    .iter()
                    .filter(|(_, task)| !task.running)
                    .map(|(id, task)| (id.clone(), task.started_at_ms))
                    .collect::<Vec<_>>();
                finished.sort_by_key(|(_, started)| *started);
                for (id, _) in finished
                    .into_iter()
                    .take(tasks.len().saturating_sub(MAX_TASK_HISTORY - 1))
                {
                    tasks.remove(&id);
                }
            }
            tasks.insert(
                task_id.clone(),
                McpTask {
                    host_id: host_id.clone(),
                    output: String::new(),
                    running: true,
                    cancelled: false,
                    exit_code: None,
                    started_at_ms: now_ms(),
                    finished_at_ms: None,
                    truncated: false,
                    cancel: cancel.clone(),
                    handle: None,
                },
            );
        }
        let context = self.context.clone();
        let shared = Arc::clone(&self.shared);
        let background_id = task_id.clone();
        let handle = tokio::spawn(async move {
            let outcome = execute_terminal_command(context, machine, command, cancel).await;
            let mut tasks = match shared.tasks.lock() {
                Ok(tasks) => tasks,
                Err(_) => return,
            };
            let Some(task) = tasks.get_mut(&background_id) else {
                return;
            };
            if !task.running && task.cancelled {
                task.finished_at_ms = Some(now_ms());
                if task.exit_code.is_none() {
                    task.exit_code = Some(130);
                }
                return;
            }
            task.running = false;
            task.finished_at_ms = Some(now_ms());
            match outcome {
                Ok(output) => {
                    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
                    if !output.stderr.is_empty() {
                        if !combined.is_empty() && !combined.ends_with('\n') {
                            combined.push('\n');
                        }
                        combined.push_str("[stderr]\n");
                        combined.push_str(&String::from_utf8_lossy(&output.stderr));
                    }
                    append_bounded(&mut task.output, &combined, MAX_TASK_OUTPUT_BYTES);
                    task.exit_code = output.exit_status.map(|status| status as i32);
                }
                Err(error) => {
                    task.exit_code = Some(1);
                    append_bounded(
                        &mut task.output,
                        &format!("[mcp] command failed: {}\n", error.code),
                        MAX_TASK_OUTPUT_BYTES,
                    );
                }
            }
        });
        if let Ok(mut tasks) = self.shared.tasks.lock()
            && let Some(task) = tasks.get_mut(&task_id)
        {
            task.handle = Some(handle);
        }
        Ok(json!({
            "task_id": task_id,
            "status": "running",
            "host_id": host_id,
        }))
    }

    async fn terminal_poll(&self, request: TerminalPollRequest) -> Result<Value, McpBackendError> {
        let mut tasks = self
            .shared
            .tasks
            .lock()
            .map_err(|_| McpBackendError::new("INTERNAL", "task lock failed"))?;
        let task = tasks
            .get_mut(&request.task_id)
            .ok_or_else(|| McpBackendError::not_found("task"))?;
        let bytes = task.output.as_bytes();
        let offset = usize::try_from(request.offset)
            .map_err(|_| McpBackendError::invalid_argument("offset is too large"))?;
        if offset > bytes.len() || !task.output.is_char_boundary(offset) {
            return Err(McpBackendError::invalid_argument("offset is invalid"));
        }
        let requested = usize::try_from(
            request
                .max_bytes
                .unwrap_or(64 * 1024)
                .clamp(1, MAX_TASK_POLL_BYTES as u32),
        )
        .unwrap_or(64 * 1024);
        let mut end = offset.saturating_add(requested).min(bytes.len());
        while end < bytes.len() && !task.output.is_char_boundary(end) {
            end += 1;
        }
        let chunk = &task.output[offset..end];
        let completed_handle = if task.running {
            None
        } else {
            task.handle.take()
        };
        let response = json!({
            "task_id": request.task_id,
            "chunk": chunk,
            "offset": offset,
            "next_offset": end,
            "running": task.running,
            "exit_code": task.exit_code,
            "truncated": task.truncated,
        });
        drop(completed_handle);
        Ok(response)
    }

    async fn terminal_stop(&self, request: TerminalStopRequest) -> Result<Value, McpBackendError> {
        let handle = {
            let mut tasks = self
                .shared
                .tasks
                .lock()
                .map_err(|_| McpBackendError::new("INTERNAL", "task lock failed"))?;
            let task = tasks
                .get_mut(&request.task_id)
                .ok_or_else(|| McpBackendError::not_found("task"))?;
            task.cancel.cancel();
            task.cancelled = true;
            task.running = false;
            task.finished_at_ms = Some(now_ms());
            if task.exit_code.is_none() {
                task.exit_code = Some(130);
            }
            task.handle.take()
        };
        if let Some(handle) = handle {
            handle.abort();
        }
        Ok(json!({
            "task_id": request.task_id,
            "status": "stopped",
            "running": false,
        }))
    }

    async fn forward_list(&self, request: ForwardListRequest) -> Result<Value, McpBackendError> {
        if let Some(host_id) = request.host_id.as_deref() {
            self.authorized_machine(host_id).await?;
        }
        let allowed = self
            .shared
            .allowed_hosts()
            .into_iter()
            .collect::<HashSet<_>>();
        let rules = self
            .shared
            .forwards
            .lock()
            .map(|forwards| forwards.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        let linked_runtime_ids = rules
            .iter()
            .filter_map(|rule| rule.runtime_forward_id)
            .collect::<HashSet<_>>();
        let mut forwards = rules
            .into_iter()
            .filter(|rule| {
                allowed.contains(&rule.host_id)
                    && request
                        .host_id
                        .as_deref()
                        .is_none_or(|host_id| rule.host_id == host_id)
            })
            .map(|rule| forward_json(&rule))
            .collect::<Vec<_>>();
        let runtime_forwards = timeout(Duration::from_secs(2), self.context.port_forwards.list())
            .await
            .map_err(|_| {
                McpBackendError::new("TIMEOUT", "listing runtime port forwards timed out")
            })?;
        for info in runtime_forwards {
            if linked_runtime_ids.contains(&info.id)
                || !allowed.contains(&info.node_id)
                || request
                    .host_id
                    .as_deref()
                    .is_some_and(|host_id| host_id != info.node_id)
            {
                continue;
            }
            forwards.push(runtime_forward_json(&info));
        }
        Ok(json!({ "forwards": forwards }))
    }

    async fn forward_create(
        &self,
        request: ForwardCreateRequest,
    ) -> Result<Value, McpBackendError> {
        self.authorized_machine(&request.host_id).await?;
        if request.mode != ForwardMode::Local {
            return Err(McpBackendError::new(
                "UNSUPPORTED_FORWARD_MODE",
                format!(
                    "forward mode {} is not supported; only local direct-tcpip forwards are available",
                    request.mode.as_str()
                ),
            ));
        }
        let listen_host = request.listen_host.as_deref().unwrap_or("127.0.0.1");
        if !matches!(listen_host, "127.0.0.1" | "localhost") {
            return Err(McpBackendError::invalid_argument(
                "listen_host must be 127.0.0.1 or localhost",
            ));
        }
        let target = TcpTarget::new(&request.target_host, request.target_port).map_err(|_| {
            McpBackendError::invalid_argument("target_host or target_port is invalid")
        })?;
        let id = format!(
            "mcp-fwd-{}",
            self.shared.next_forward_id.fetch_add(1, Ordering::Relaxed)
        );
        let rule = McpForwardRule {
            id: id.clone(),
            host_id: request.host_id,
            name: request
                .name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| id.clone()),
            mode: ForwardMode::Local,
            listen_host: "127.0.0.1".to_owned(),
            listen_port: request.listen_port.unwrap_or(0),
            target_host: target.host().to_owned(),
            target_port: target.port(),
            running: false,
            runtime_forward_id: None,
        };
        {
            let mut forwards = self
                .shared
                .forwards
                .lock()
                .map_err(|_| McpBackendError::new("INTERNAL", "forward lock failed"))?;
            if forwards.len() >= MAX_FORWARD_RULES {
                return Err(McpBackendError::new(
                    "FORWARD_LIMIT",
                    format!("at most {MAX_FORWARD_RULES} MCP forward rules may exist"),
                ));
            }
            forwards.insert(id, rule.clone());
        }
        Ok(forward_json(&rule))
    }

    async fn forward_start(&self, request: ForwardIdRequest) -> Result<Value, McpBackendError> {
        if let Some(runtime_id) = parse_runtime_forward_id(&request.forward_id) {
            return Err(McpBackendError::invalid_argument(format!(
                "runtime forward {runtime_id} is already running"
            )));
        }
        let rule = self.forward_rule(&request.forward_id)?;
        let machine = self.ensure_host_online(&rule.host_id).await?;
        if rule.running && rule.runtime_forward_id.is_some() {
            return Ok(forward_json(&rule));
        }
        let ssh_config = self.resolve_ssh_config(&machine).await?;
        let node_name = if machine.name.trim().is_empty() {
            machine.host.clone()
        } else {
            machine.name.clone()
        };
        let info = self
            .context
            .port_forwards
            .start(
                machine.id.as_str(),
                &node_name,
                ssh_config,
                rule.listen_port,
                &rule.target_host,
                rule.target_port,
            )
            .await
            .map_err(map_runtime_error)?;
        let updated = {
            let mut forwards = self
                .shared
                .forwards
                .lock()
                .map_err(|_| McpBackendError::new("INTERNAL", "forward lock failed"))?;
            let stored = forwards
                .get_mut(&request.forward_id)
                .ok_or_else(|| McpBackendError::not_found("forward"))?;
            stored.running = true;
            stored.runtime_forward_id = Some(info.id);
            stored.listen_host = "127.0.0.1".to_owned();
            stored.listen_port = info.local_address.port();
            stored.clone()
        };
        Ok(forward_json(&updated))
    }

    async fn forward_stop(&self, request: ForwardIdRequest) -> Result<Value, McpBackendError> {
        if let Some(runtime_id) = parse_runtime_forward_id(&request.forward_id) {
            let info = self
                .context
                .port_forwards
                .list()
                .await
                .into_iter()
                .find(|info| info.id == runtime_id)
                .ok_or_else(|| McpBackendError::not_found("forward"))?;
            self.authorized_machine(&info.node_id).await?;
            self.context
                .port_forwards
                .stop(runtime_id)
                .await
                .map_err(map_runtime_error)?;
            let mut value = runtime_forward_json(&info);
            value["running"] = Value::Bool(false);
            return Ok(value);
        }
        let rule = self.forward_rule(&request.forward_id)?;
        self.authorized_machine(&rule.host_id).await?;
        if let Some(runtime_id) = rule.runtime_forward_id {
            self.context
                .port_forwards
                .stop(runtime_id)
                .await
                .map_err(map_runtime_error)?;
        }
        let updated = {
            let mut forwards = self
                .shared
                .forwards
                .lock()
                .map_err(|_| McpBackendError::new("INTERNAL", "forward lock failed"))?;
            let stored = forwards
                .get_mut(&request.forward_id)
                .ok_or_else(|| McpBackendError::not_found("forward"))?;
            stored.running = false;
            stored.runtime_forward_id = None;
            stored.clone()
        };
        Ok(forward_json(&updated))
    }

    async fn forward_remove(&self, request: ForwardIdRequest) -> Result<Value, McpBackendError> {
        if let Some(runtime_id) = parse_runtime_forward_id(&request.forward_id) {
            let info = self
                .context
                .port_forwards
                .list()
                .await
                .into_iter()
                .find(|info| info.id == runtime_id)
                .ok_or_else(|| McpBackendError::not_found("forward"))?;
            self.authorized_machine(&info.node_id).await?;
            self.context
                .port_forwards
                .stop(runtime_id)
                .await
                .map_err(map_runtime_error)?;
            return Ok(json!({
                "forward_id": request.forward_id,
                "removed": true,
            }));
        }
        let rule = self.forward_rule(&request.forward_id)?;
        self.authorized_machine(&rule.host_id).await?;
        if let Some(runtime_id) = rule.runtime_forward_id {
            self.context
                .port_forwards
                .stop(runtime_id)
                .await
                .map_err(map_runtime_error)?;
        }
        let removed = self
            .shared
            .forwards
            .lock()
            .map_err(|_| McpBackendError::new("INTERNAL", "forward lock failed"))?
            .remove(&request.forward_id)
            .is_some();
        if !removed {
            return Err(McpBackendError::not_found("forward"));
        }
        Ok(json!({
            "forward_id": request.forward_id,
            "removed": true,
        }))
    }

    async fn read_file(&self, request: FileReadRequest) -> Result<Value, McpBackendError> {
        let machine = self.authorized_machine(&request.host_id).await?;
        let path = validate_remote_file_path(&request.path)?;
        let offset = usize::try_from(request.offset)
            .map_err(|_| McpBackendError::invalid_argument("offset is too large"))?;
        let requested = usize::try_from(
            request
                .max_bytes
                .unwrap_or(64 * 1024)
                .clamp(1, MAX_MCP_FILE_BYTES as u32),
        )
        .unwrap_or(64 * 1024);
        let (connection, client) = self.open_sftp(&machine, CancellationToken::new()).await?;
        let result = client.read_file(&path, MAX_MCP_FILE_BYTES as u64).await;
        let _ = client.close().await;
        let _ = connection.close().await;
        let (data, stat) = result.map_err(map_sftp_error)?;
        if offset > data.len() {
            return Err(McpBackendError::invalid_argument(
                "offset is beyond the end of the file",
            ));
        }
        let end = offset.saturating_add(requested).min(data.len());
        Ok(json!({
            "host_id": request.host_id,
            "path": path,
            "content": String::from_utf8_lossy(&data[offset..end]),
            "offset": offset,
            "next_offset": end,
            "eof": end == data.len(),
            "total_bytes": data.len(),
            "revision": revision_from_stat(&stat),
        }))
    }

    async fn write_file(&self, request: FileWriteRequest) -> Result<Value, McpBackendError> {
        let machine = self.authorized_machine(&request.host_id).await?;
        let path = validate_remote_file_path(&request.path)?;
        if request.content.len() > MAX_MCP_FILE_BYTES {
            return Err(McpBackendError::new(
                "FILE_TOO_LARGE",
                format!("content exceeds the {MAX_MCP_FILE_BYTES}-byte MCP file limit"),
            ));
        }
        let expected = request
            .expected_revision
            .as_deref()
            .map(parse_revision)
            .transpose()?;
        let (connection, client) = self.open_sftp(&machine, CancellationToken::new()).await?;
        if request.create_parents.unwrap_or(false)
            && let Err(error) = ensure_remote_parents(&client, &path).await
        {
            let _ = client.close().await;
            let _ = connection.close().await;
            return Err(error);
        }
        let result = client
            .write_file(&path, request.content.as_bytes(), expected.as_ref())
            .await;
        let _ = client.close().await;
        let _ = connection.close().await;
        let stat = result.map_err(map_sftp_error)?;
        Ok(json!({
            "host_id": request.host_id,
            "path": path,
            "bytes_written": request.content.len(),
            "revision": revision_from_stat(&stat),
        }))
    }

    async fn local_proxy_status(
        &self,
        request: LocalProxyRequest,
    ) -> Result<Value, McpBackendError> {
        self.authorized_machine(&request.host_id).await?;
        let entry = self.proxy_entry(&request.host_id);
        Ok(proxy_status_json(&request.host_id, entry.as_ref()))
    }

    async fn local_proxy_test(&self, request: LocalProxyRequest) -> Result<Value, McpBackendError> {
        self.authorized_machine(&request.host_id).await?;
        let entry = self.proxy_entry(&request.host_id);
        let Some(entry) = entry.filter(|entry| !entry.server.is_closed()) else {
            return Ok(json!({
                "host_id": request.host_id,
                "ok": false,
                "message": "local proxy is not running",
            }));
        };
        let reachable = timeout(
            Duration::from_secs(1),
            TcpStream::connect(entry.server.local_addr()),
        )
        .await
        .is_ok_and(|result| result.is_ok());
        Ok(json!({
            "host_id": request.host_id,
            "ok": reachable,
            "message": if reachable { "local proxy is reachable" } else { "local proxy is not reachable" },
        }))
    }

    async fn local_proxy_start(
        &self,
        request: LocalProxyRequest,
    ) -> Result<Value, McpBackendError> {
        let machine = self.ensure_host_online(&request.host_id).await?;
        if request.remote_port == Some(0) {
            return Err(McpBackendError::invalid_argument(
                "remote_port must be non-zero when specified",
            ));
        }
        if let Some(existing) = self.proxy_entry(&request.host_id)
            && !existing.server.is_closed()
        {
            if request
                .remote_port
                .is_none_or(|port| port == existing.remote_port)
            {
                return Ok(proxy_status_json(&request.host_id, Some(&existing)));
            }
            return Err(McpBackendError::new(
                "ALREADY_RUNNING",
                "a local proxy for this host is already running on another port",
            ));
        }
        if self
            .shared
            .proxies
            .lock()
            .map_err(|_| McpBackendError::new("INTERNAL", "proxy lock failed"))?
            .len()
            >= MAX_LOCAL_PROXIES
        {
            return Err(McpBackendError::new(
                "PROXY_LIMIT",
                format!("at most {MAX_LOCAL_PROXIES} local proxies may run"),
            ));
        }
        let requested_port = request.remote_port.unwrap_or(0);
        let ssh_config = self.resolve_ssh_config(&machine).await?;
        let connection = SshConnection::connect(&ssh_config, CancellationToken::new())
            .await
            .map_err(map_transport_error)?;
        let connector: Arc<dyn DirectTcpIpConnector> = Arc::new(connection);
        let config = LocalProxyConfig::new().with_bind_addr(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            requested_port,
        ));
        let server = match LocalProxyServer::start(Arc::clone(&connector), config).await {
            Ok(server) => server,
            Err(error) => {
                let _ = connector.close().await;
                return Err(McpBackendError::new(
                    "PROXY_START_FAILED",
                    error.to_string(),
                ));
            }
        };
        let actual_port = server.port();
        let entry = McpProxyEntry {
            server,
            connector,
            remote_port: actual_port,
        };
        let status = proxy_status_json(&request.host_id, Some(&entry));
        self.shared
            .proxies
            .lock()
            .map_err(|_| McpBackendError::new("INTERNAL", "proxy lock failed"))?
            .insert(request.host_id, entry);
        Ok(status)
    }

    async fn local_proxy_stop(&self, request: LocalProxyRequest) -> Result<Value, McpBackendError> {
        self.authorized_machine(&request.host_id).await?;
        let entry = self
            .shared
            .proxies
            .lock()
            .map_err(|_| McpBackendError::new("INTERNAL", "proxy lock failed"))?
            .remove(&request.host_id);
        if let Some(entry) = entry {
            entry.server.close().await;
            let _ = entry.connector.close().await;
        }
        Ok(json!({
            "host_id": request.host_id,
            "running": false,
        }))
    }

    async fn shutdown(&self) {
        for task in self.shared.take_tasks() {
            task.cancel.cancel();
            if let Some(handle) = task.handle {
                handle.abort();
            }
        }
        for proxy in self.shared.take_proxies() {
            proxy.server.close().await;
            let _ = proxy.connector.close().await;
        }
        for forward in self.shared.take_forwards() {
            if let Some(runtime_id) = forward.runtime_forward_id {
                let _ = self.context.port_forwards.stop(runtime_id).await;
            }
        }
    }
}

impl RuntimeMcpBackend {
    fn forward_rule(&self, forward_id: &str) -> Result<McpForwardRule, McpBackendError> {
        self.shared
            .forwards
            .lock()
            .map_err(|_| McpBackendError::new("INTERNAL", "forward lock failed"))?
            .get(forward_id)
            .cloned()
            .ok_or_else(|| McpBackendError::not_found("forward"))
    }

    fn proxy_entry(&self, host_id: &str) -> Option<McpProxyEntry> {
        let entry = self
            .shared
            .proxies
            .lock()
            .ok()?
            .get(host_id)
            .map(|entry| McpProxyEntry {
                server: Arc::clone(&entry.server),
                connector: Arc::clone(&entry.connector),
                remote_port: entry.remote_port,
            })?;
        (!entry.server.is_closed()).then_some(entry)
    }
}

async fn execute_terminal_command(
    context: McpRuntimeContext,
    machine: Machine,
    command: String,
    cancel: CancellationToken,
) -> Result<orbit_transport::CommandOutput, BackendTaskError> {
    let known_hosts = context.paths.data_dir.join("known-hosts");
    let config = build_ssh_config_resolved(context.repository.as_ref(), &machine, &known_hosts)
        .await
        .map_err(BackendTaskError::from_transport)?;
    let connection = SshConnection::connect(&config, cancel.child_token())
        .await
        .map_err(BackendTaskError::from_transport)?;
    let result = connection
        .run_command(&command, cancel.child_token(), MAX_TASK_OUTPUT_BYTES / 2)
        .await
        .map_err(BackendTaskError::from_transport);
    let _ = connection.close().await;
    result
}

struct BackendTaskError {
    code: &'static str,
}

impl BackendTaskError {
    fn from_transport(error: TransportError) -> Self {
        Self { code: error.code() }
    }
}

impl NativeRuntime {
    pub fn get_mcp_config_blocking(&self) -> Result<McpRuntimeConfig, RuntimeError> {
        let config = self.load_or_init_mcp_config_blocking()?;
        let audit = self.mcp_service().shared.merged_audit(&config.audit);
        let mut config = config;
        config.audit = audit;
        Ok(config)
    }

    pub async fn get_mcp_config(&self) -> Result<McpRuntimeConfig, RuntimeError> {
        self.get_mcp_config_blocking()
    }

    pub fn save_mcp_config_blocking(
        &self,
        config: McpRuntimeConfig,
    ) -> Result<McpRuntimeConfig, RuntimeError> {
        browser_runtime()?.block_on(self.save_mcp_config(config))
    }

    pub async fn save_mcp_config(
        &self,
        mut config: McpRuntimeConfig,
    ) -> Result<McpRuntimeConfig, RuntimeError> {
        let service = Arc::clone(self.mcp_service());
        let _guard = service.lifecycle.lock().await;
        let existing = self.load_or_init_mcp_config_blocking()?;
        let merged_audit = service.shared.merged_audit(&existing.audit);
        config.audit = merged_audit;
        let config = normalize_mcp_config(config)?;
        let security_changed = existing.enabled != config.enabled
            || existing.access_level != config.access_level
            || existing.port != config.port
            || existing.token != config.token;
        if service.is_running() && (security_changed || !config.enabled) {
            self.stop_running_mcp_locked().await?;
        }
        self.store_mcp_config_blocking(&config)?;
        if let Ok(mut allowed) = service.shared.allowed_host_ids.lock() {
            *allowed = config.allowed_host_ids.clone();
        }
        Ok(config)
    }

    pub fn rotate_mcp_token_blocking(&self) -> Result<McpRuntimeConfig, RuntimeError> {
        browser_runtime()?.block_on(self.rotate_mcp_token())
    }

    pub async fn rotate_mcp_token(&self) -> Result<McpRuntimeConfig, RuntimeError> {
        let service = Arc::clone(self.mcp_service());
        let _guard = service.lifecycle.lock().await;
        let mut config = self.load_or_init_mcp_config_blocking()?;
        let merged_audit = service.shared.merged_audit(&config.audit);
        if service.is_running() {
            self.stop_running_mcp_locked().await?;
        }
        config.token = generate_mcp_token()?;
        config.audit = merged_audit;
        let config = normalize_mcp_config(config)?;
        self.store_mcp_config_blocking(&config)?;
        Ok(config)
    }

    pub fn mcp_status_blocking(&self) -> Result<McpRuntimeStatus, RuntimeError> {
        browser_runtime()?.block_on(self.mcp_status())
    }

    pub async fn mcp_status(&self) -> Result<McpRuntimeStatus, RuntimeError> {
        let config = self.get_mcp_config_blocking()?;
        let service = self.mcp_service();
        let finished = {
            let mut running = service
                .running
                .lock()
                .map_err(|_| RuntimeError::Internal("MCP 服务锁已损坏".to_owned()))?;
            if running
                .as_ref()
                .is_some_and(|running| running.task.is_finished())
            {
                running.take()
            } else {
                None
            }
        };
        let local_addr = if let Some(finished) = finished {
            let addr = finished.local_addr;
            let _ = finished.task.await;
            finished.backend.shutdown().await;
            Some(addr)
        } else {
            service
                .running
                .lock()
                .ok()
                .and_then(|running| running.as_ref().map(|running| running.local_addr))
        };
        self.persist_mcp_audit_if_initialized_blocking()?;
        Ok(McpRuntimeStatus {
            config,
            running: local_addr.is_some() && service.is_running(),
            local_addr: local_addr.filter(|_| service.is_running()),
            active_tasks: service.shared.active_task_count(),
            active_forwards: service.shared.active_forward_count(),
            active_proxies: service.shared.active_proxy_count(),
            last_error: service
                .shared
                .last_server_error
                .lock()
                .ok()
                .and_then(|error| error.clone()),
        })
    }

    pub fn start_mcp_server_blocking(&self) -> Result<McpRuntimeStatus, RuntimeError> {
        browser_runtime()?.block_on(self.start_mcp_server())
    }

    pub async fn start_mcp_server(&self) -> Result<McpRuntimeStatus, RuntimeError> {
        let service = Arc::clone(self.mcp_service());
        let _guard = service.lifecycle.lock().await;
        let config = self.load_or_init_mcp_config_blocking()?;
        if !config.enabled {
            return Err(RuntimeError::InvalidArgument(
                "MCP 服务未启用；请先在设置中启用并确认安全策略".to_owned(),
            ));
        }
        if service.is_running() {
            drop(_guard);
            return self.mcp_status().await;
        }
        let context = self.mcp_context().ok_or(RuntimeError::Locked)?;
        service.shared.configure(&config);
        let backend = Arc::new(RuntimeMcpBackend::new(context, Arc::clone(&service.shared)));
        let processor = build_mcp_processor(
            Arc::clone(&backend) as Arc<dyn McpBackend>,
            Arc::clone(&service.shared),
            config.access_level,
        )?;
        let http_config = McpHttpConfig {
            enabled: true,
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), config.port),
            bearer_token: config.token.clone(),
            ..McpHttpConfig::default()
        };
        let server = match McpHttpServer::bind(processor, http_config).await {
            Ok(server) => server,
            Err(error) => {
                let message = format!("无法绑定 MCP HTTP 服务: {error}");
                set_shared_last_error(&service.shared, Some(message.clone()));
                return Err(RuntimeError::InvalidArgument(message));
            }
        };
        let local_addr = server
            .local_addr()
            .map_err(|error| RuntimeError::Internal(format!("读取 MCP 监听地址失败: {error}")))?;
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let task_backend = Arc::clone(&backend);
        let shared = Arc::clone(&service.shared);
        let task = tokio::spawn(async move {
            let result = server.serve(task_cancel).await;
            task_backend.shutdown().await;
            if let Err(error) = result {
                set_shared_last_error(&shared, Some(format!("MCP HTTP 服务异常退出: {error}")));
            }
        });
        *service
            .running
            .lock()
            .map_err(|_| RuntimeError::Internal("MCP 服务锁已损坏".to_owned()))? =
            Some(McpRunningServer {
                local_addr,
                cancel,
                task,
                backend,
            });
        set_shared_last_error(&service.shared, None);
        drop(_guard);
        self.mcp_status().await
    }

    pub fn stop_mcp_server_blocking(&self) -> Result<McpRuntimeStatus, RuntimeError> {
        browser_runtime()?.block_on(self.stop_mcp_server())
    }

    pub async fn stop_mcp_server(&self) -> Result<McpRuntimeStatus, RuntimeError> {
        let service = Arc::clone(self.mcp_service());
        let _guard = service.lifecycle.lock().await;
        self.stop_running_mcp_locked().await?;
        drop(_guard);
        self.mcp_status().await
    }

    async fn stop_running_mcp_locked(&self) -> Result<(), RuntimeError> {
        let service = self.mcp_service();
        let running = service
            .running
            .lock()
            .map_err(|_| RuntimeError::Internal("MCP 服务锁已损坏".to_owned()))?
            .take();
        if let Some(mut running) = running {
            running.cancel.cancel();
            match timeout(MCP_SHUTDOWN_TIMEOUT, &mut running.task).await {
                Ok(_) => {}
                Err(_) => {
                    running.task.abort();
                    set_shared_last_error(
                        &service.shared,
                        Some("MCP HTTP 服务关闭超时，已中止后台任务".to_owned()),
                    );
                }
            }
            running.backend.shutdown().await;
        }
        self.persist_mcp_audit_if_initialized_blocking()?;
        Ok(())
    }

    pub fn run_mcp_stdio_blocking(&self) -> Result<(), RuntimeError> {
        browser_runtime()?.block_on(self.run_mcp_stdio())
    }

    pub async fn run_mcp_stdio(&self) -> Result<(), RuntimeError> {
        let service = Arc::clone(self.mcp_service());
        let _guard = service.lifecycle.lock().await;
        let config = self.load_or_init_mcp_config_blocking()?;
        if !config.enabled {
            return Err(RuntimeError::InvalidArgument(
                "MCP 服务未启用；请先在设置中启用后再运行 --mcp-stdio".to_owned(),
            ));
        }
        if service.is_running() {
            return Err(RuntimeError::InvalidArgument(
                "MCP HTTP 服务正在运行；请先停止 HTTP 服务再使用 --mcp-stdio".to_owned(),
            ));
        }
        let context = self.mcp_context().ok_or(RuntimeError::Locked)?;
        service.shared.configure(&config);
        let backend = Arc::new(RuntimeMcpBackend::new(context, Arc::clone(&service.shared)));
        let processor = build_mcp_processor(
            Arc::clone(&backend) as Arc<dyn McpBackend>,
            Arc::clone(&service.shared),
            config.access_level,
        )?;
        let result = serve_standard_stdio(processor)
            .await
            .map_err(|error| RuntimeError::Internal(format!("MCP stdio 服务失败: {error}")));
        backend.shutdown().await;
        self.persist_mcp_audit_if_initialized_blocking()?;
        result
    }

    pub(crate) fn mcp_persist_audit_before_lock(&self) {
        if self.mcp_context().is_some()
            && let Err(error) = self.persist_mcp_audit_if_initialized_blocking()
        {
            let _ = error;
        }
    }

    fn persist_mcp_audit_if_initialized_blocking(&self) -> Result<(), RuntimeError> {
        let codec = self.ai_codec()?;
        let settings = self.settings_blocking()?;
        if !settings.extra.contains_key(MCP_CONFIG_SETTING_KEY) {
            return Ok(());
        }
        let mut config = decode_mcp_config(&settings, &codec)?;
        let merged = self.mcp_service().shared.merged_audit(&config.audit);
        if config.audit == merged {
            return Ok(());
        }
        config.audit = merged;
        config.validate()?;
        self.store_mcp_config_blocking(&config)
    }

    fn load_or_init_mcp_config_blocking(&self) -> Result<McpRuntimeConfig, RuntimeError> {
        let codec = self.ai_codec()?;
        let settings = self.settings_blocking()?;
        if settings.extra.contains_key(MCP_CONFIG_SETTING_KEY) {
            let mut config = decode_mcp_config(&settings, &codec)?;
            if config.token.is_empty() {
                config.token = generate_mcp_token()?;
                let config = normalize_mcp_config(config)?;
                self.store_mcp_config_blocking(&config)?;
                return Ok(config);
            }
            return Ok(config);
        }
        let config = McpRuntimeConfig {
            token: generate_mcp_token()?,
            ..McpRuntimeConfig::default()
        };
        let config = normalize_mcp_config(config)?;
        self.store_mcp_config_blocking(&config)?;
        Ok(config)
    }

    fn store_mcp_config_blocking(&self, config: &McpRuntimeConfig) -> Result<(), RuntimeError> {
        let codec = self.ai_codec()?;
        let json = serde_json::to_string(config).map_err(|error| {
            RuntimeError::InvalidArgument(format!("无法编码 MCP 配置: {error}"))
        })?;
        let encoded = codec.encrypt(&json)?;
        self.update_settings_blocking(move |settings| {
            settings.extra.insert(
                MCP_CONFIG_SETTING_KEY.to_owned(),
                Value::String(encoded.clone()),
            );
        })?;
        Ok(())
    }
}

#[allow(clippy::items_after_test_module)]
#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Read as _, Write as _};

    use orbit_domain::{MachineInput, SecretString};

    use super::*;

    #[test]
    fn config_is_encrypted_and_http_lifecycle_starts_and_stops() {
        let temp = tempfile::tempdir().expect("tempdir");
        let paths = RuntimePaths::for_data_dir(temp.path());
        let runtime = NativeRuntime::open(paths.clone()).expect("runtime");
        let node = runtime
            .create_node_blocking(MachineInput {
                name: Some("MCP Host".to_owned()),
                host: Some("127.0.0.1".to_owned()),
                port: Some(22),
                user: Some("ops".to_owned()),
                auth_method: Some("password".to_owned()),
                auth_value: Some(SecretString::from("secret")),
                ..MachineInput::default()
            })
            .expect("node");
        let token = generate_mcp_token().expect("token");
        let config = McpRuntimeConfig {
            enabled: true,
            access_level: McpAccessLevel::Observe,
            port: 0,
            token: token.clone(),
            allowed_host_ids: vec![node.id.to_string()],
            audit: Vec::new(),
        };
        runtime
            .save_mcp_config_blocking(config)
            .expect("save config");
        let raw_database = fs::read(&paths.database).expect("database bytes");
        assert!(
            !raw_database
                .windows(token.len())
                .any(|window| window == token.as_bytes()),
            "MCP token must not be stored in plaintext"
        );
        drop(runtime);

        let runtime = NativeRuntime::open(paths).expect("reopen");
        let loaded = runtime.get_mcp_config_blocking().expect("load config");
        assert_eq!(loaded.token, token);
        assert_eq!(loaded.allowed_host_ids, vec![node.id.to_string()]);

        let status = runtime.start_mcp_server_blocking().expect("start server");
        assert!(status.running);
        let address = status.local_addr.expect("loopback address");
        let mut stream = std::net::TcpStream::connect(address).expect("connect health");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        write!(
            stream,
            "GET /health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
        )
        .expect("write health");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("read health");
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");

        let stopped = runtime.stop_mcp_server_blocking().expect("stop server");
        assert!(!stopped.running);
        assert!(stopped.local_addr.is_none());
    }
}

fn build_mcp_processor(
    backend: Arc<dyn McpBackend>,
    shared: Arc<McpShared>,
    access_level: McpAccessLevel,
) -> Result<Arc<McpProcessor>, RuntimeError> {
    let authorizer = (access_level == McpAccessLevel::Ask)
        .then(|| Arc::new(RuntimeMcpAskAuthorizer) as Arc<dyn McpAuthorizer>);
    let audit = Some(Arc::new(RuntimeMcpAuditSink { shared }) as Arc<dyn McpAuditSink>);
    let config = McpServerConfig {
        access_level,
        authorizer,
        audit,
        ..McpServerConfig::default()
    };
    McpProcessor::new(backend, config)
        .map(Arc::new)
        .map_err(|error| RuntimeError::InvalidArgument(format!("MCP 配置无效: {error:?}")))
}

fn decode_mcp_config(
    settings: &WorkspaceSettings,
    codec: &SecretCodec,
) -> Result<McpRuntimeConfig, RuntimeError> {
    let encoded = settings
        .extra
        .get(MCP_CONFIG_SETTING_KEY)
        .and_then(Value::as_str)
        .ok_or_else(|| RuntimeError::InvalidArgument("MCP 配置必须是加密字符串".to_owned()))?;
    let json = codec.decrypt(encoded)?;
    let config: McpRuntimeConfig = serde_json::from_str(&json)
        .map_err(|_| RuntimeError::InvalidArgument("MCP 配置无法解码".to_owned()))?;
    config.validate()?;
    Ok(config)
}

fn normalize_mcp_config(mut config: McpRuntimeConfig) -> Result<McpRuntimeConfig, RuntimeError> {
    if config.token.is_empty() {
        config.token = generate_mcp_token()?;
    }
    let mut seen = HashSet::new();
    let mut allowed = Vec::new();
    for host_id in config.allowed_host_ids {
        let host_id = host_id.trim().to_owned();
        validate_host_id(&host_id)?;
        if seen.insert(host_id.clone()) {
            allowed.push(host_id);
        }
    }
    config.allowed_host_ids = allowed;
    truncate_audit(&mut config.audit);
    config.validate()?;
    Ok(config)
}

fn truncate_audit(audit: &mut Vec<McpAuditEvent>) {
    if audit.len() > MAX_AUDIT_EVENTS {
        let excess = audit.len() - MAX_AUDIT_EVENTS;
        audit.drain(..excess);
    }
}

fn validate_host_id(host_id: &str) -> Result<(), RuntimeError> {
    if host_id.trim() != host_id
        || host_id.is_empty()
        || host_id.len() > 128
        || host_id
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(RuntimeError::InvalidArgument(
            "MCP 授权主机 ID 格式无效".to_owned(),
        ));
    }
    Ok(())
}

fn validate_shell_cwd(cwd: &str) -> Result<(), McpBackendError> {
    if cwd.trim().is_empty() || cwd.chars().count() > 4096 || cwd.chars().any(char::is_control) {
        return Err(McpBackendError::invalid_argument("cwd is invalid"));
    }
    Ok(())
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn validate_remote_file_path(path: &str) -> Result<String, McpBackendError> {
    if path.trim().is_empty()
        || path.len() > 4096
        || path.chars().any(char::is_control)
        || path.contains('\\')
        || !path.starts_with('/')
        || path == "/"
    {
        return Err(McpBackendError::invalid_argument(
            "path must be an absolute remote path without control characters or traversal",
        ));
    }
    let segments = path[1..].split('/').collect::<Vec<_>>();
    if segments
        .iter()
        .any(|segment| segment.is_empty() || *segment == "." || *segment == "..")
    {
        return Err(McpBackendError::invalid_argument(
            "path contains an invalid component",
        ));
    }
    Ok(path.to_owned())
}

async fn ensure_remote_parents(client: &SftpClient, path: &str) -> Result<(), McpBackendError> {
    let segments = path[1..].split('/').collect::<Vec<_>>();
    for index in 0..segments.len().saturating_sub(1) {
        let prefix = format!("/{}", segments[..=index].join("/"));
        if let Some(stat) = client.lstat(&prefix).await.map_err(map_sftp_error)? {
            if stat.is_symlink || !stat.is_dir {
                return Err(McpBackendError::new(
                    "UNSAFE_PARENT",
                    "a parent path component is not a regular directory",
                ));
            }
        } else {
            client.create_dir(&prefix).await.map_err(map_sftp_error)?;
        }
    }
    Ok(())
}

fn revision_from_stat(stat: &SftpFileStat) -> String {
    format!("{}:{}", stat.size, stat.modified_ms.unwrap_or(-1))
}

fn parse_revision(value: &str) -> Result<SftpFileStat, McpBackendError> {
    let (size, modified) = value
        .split_once(':')
        .ok_or_else(|| McpBackendError::invalid_argument("expected_revision is invalid"))?;
    let size = size
        .parse::<u64>()
        .map_err(|_| McpBackendError::invalid_argument("expected_revision is invalid"))?;
    let modified = modified
        .parse::<i64>()
        .map_err(|_| McpBackendError::invalid_argument("expected_revision is invalid"))?;
    Ok(SftpFileStat {
        size,
        modified_ms: (modified >= 0).then_some(modified),
        is_dir: false,
        is_file: true,
        is_symlink: false,
    })
}

fn forward_json(rule: &McpForwardRule) -> Value {
    json!({
        "forward_id": rule.id,
        "host_id": rule.host_id,
        "name": rule.name,
        "mode": rule.mode.as_str(),
        "listen_host": rule.listen_host,
        "listen_port": rule.listen_port,
        "target_host": rule.target_host,
        "target_port": rule.target_port,
        "running": rule.running,
        "source": "mcp",
    })
}

fn runtime_forward_json(info: &crate::forward::PortForwardInfo) -> Value {
    json!({
        "forward_id": format!("runtime-{}", info.id),
        "host_id": info.node_id,
        "name": format!("runtime-{}", info.id),
        "mode": "local",
        "listen_host": info.local_address.ip().to_string(),
        "listen_port": info.local_address.port(),
        "target_host": info.remote_host,
        "target_port": info.remote_port,
        "running": true,
        "source": "runtime",
    })
}

fn parse_runtime_forward_id(value: &str) -> Option<u64> {
    value.strip_prefix("runtime-")?.parse().ok()
}

fn proxy_status_json(host_id: &str, entry: Option<&McpProxyEntry>) -> Value {
    let Some(entry) = entry.filter(|entry| !entry.server.is_closed()) else {
        return json!({
            "host_id": host_id,
            "running": false,
            "remote_port": null,
            "local_port": null,
            "server_proxy_url": null,
            "socks_proxy_url": null,
        });
    };
    let addr = entry.server.local_addr();
    let stats = entry.server.stats();
    json!({
        "host_id": host_id,
        "running": true,
        "remote_port": entry.remote_port,
        "local_port": addr.port(),
        "local_addr": addr.to_string(),
        "server_proxy_url": format!("http://127.0.0.1:{}", addr.port()),
        "socks_proxy_url": format!("socks5h://127.0.0.1:{}", addr.port()),
        "stats": {
            "active_connections": stats.active_connections,
            "total_connections": stats.total_connections,
            "rejected_connections": stats.rejected_connections,
            "completed_connections": stats.completed_connections,
            "socks_connections": stats.socks_connections,
            "http_connections": stats.http_connections,
            "auth_failures": stats.auth_failures,
            "forwarded_connections": stats.forwarded_connections,
        }
    })
}

fn machine_status_name(status: MachineStatus) -> &'static str {
    match status {
        MachineStatus::Online => "online",
        MachineStatus::Offline => "offline",
        MachineStatus::Unchecked => "unchecked",
    }
}

fn append_bounded(output: &mut String, addition: &str, max_bytes: usize) {
    if output.len() >= max_bytes {
        return;
    }
    let remaining = max_bytes - output.len();
    if addition.len() <= remaining {
        output.push_str(addition);
        return;
    }
    let mut end = remaining;
    while end > 0 && !addition.is_char_boundary(end) {
        end -= 1;
    }
    output.push_str(&addition[..end]);
}

fn map_repository_error(error: orbit_domain::OrbitError) -> McpBackendError {
    McpBackendError::new(error.code.to_string(), error.message)
}

fn map_transport_error(error: TransportError) -> McpBackendError {
    McpBackendError::new(error.code(), error.to_string())
}

fn map_sftp_error(error: TransportError) -> McpBackendError {
    match error {
        TransportError::SftpTooLarge(_) => McpBackendError::new(
            "FILE_TOO_LARGE",
            format!("remote file exceeds the {MAX_MCP_FILE_BYTES}-byte limit"),
        ),
        other => McpBackendError::new(other.code(), other.to_string()),
    }
}

fn map_runtime_error(error: RuntimeError) -> McpBackendError {
    McpBackendError::new(error.code(), error.to_string())
}

fn set_shared_last_error(shared: &McpShared, message: Option<String>) {
    if let Ok(mut error) = shared.last_server_error.lock() {
        *error = message;
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

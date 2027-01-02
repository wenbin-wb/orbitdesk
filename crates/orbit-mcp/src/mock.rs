use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::backend::{
    FileReadRequest, FileWriteRequest, ForwardCreateRequest, ForwardIdRequest, ForwardListRequest,
    ForwardMode, ListHostsRequest, ListSessionsRequest, LocalProxyRequest, McpBackend,
    McpBackendError, TerminalPollRequest, TerminalStartRequest, TerminalStopRequest,
};

#[derive(Clone)]
pub struct MockMcpBackend {
    state: Arc<Mutex<MockState>>,
}

struct MockState {
    hosts: Vec<MockHost>,
    tasks: HashMap<String, MockTask>,
    next_task_id: u64,
    forwards: BTreeMap<String, MockForward>,
    next_forward_id: u64,
    files: HashMap<(String, String), MockFile>,
    proxies: HashMap<String, MockProxy>,
}

struct MockHost {
    id: &'static str,
    name: &'static str,
    address: &'static str,
    group: &'static str,
}

struct MockTask {
    host_id: String,
    output: String,
    running: bool,
    cancelled: bool,
    exit_code: Option<i32>,
    handle: Option<JoinHandle<()>>,
}

#[derive(Clone)]
struct MockForward {
    id: String,
    host_id: String,
    name: String,
    mode: ForwardMode,
    listen_host: String,
    listen_port: u16,
    target_host: String,
    target_port: u16,
    running: bool,
}

struct MockFile {
    content: String,
    revision: u64,
}

#[derive(Default)]
struct MockProxy {
    running: bool,
    remote_port: Option<u16>,
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            hosts: vec![
                MockHost {
                    id: "edge-01",
                    name: "edge-gateway-01",
                    address: "10.0.12.8",
                    group: "prod",
                },
                MockHost {
                    id: "edge-02",
                    name: "edge-worker-02",
                    address: "10.0.12.9",
                    group: "prod/web",
                },
                MockHost {
                    id: "lab-01",
                    name: "lab-node-01",
                    address: "10.0.50.10",
                    group: "lab",
                },
                MockHost {
                    id: "local-01",
                    name: "ungrouped-node",
                    address: "192.0.2.20",
                    group: "",
                },
            ],
            tasks: HashMap::new(),
            next_task_id: 1,
            forwards: BTreeMap::new(),
            next_forward_id: 1,
            files: HashMap::new(),
            proxies: HashMap::new(),
        }
    }
}

impl MockMcpBackend {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(MockState::default())),
        }
    }

    pub fn running_task_count(&self) -> usize {
        self.state()
            .tasks
            .values()
            .filter(|task| task.running)
            .count()
    }

    pub fn task_output_contains(&self, task_id: &str, text: &str) -> bool {
        self.state()
            .tasks
            .get(task_id)
            .is_some_and(|task| task.output.contains(text))
    }

    fn state(&self) -> MutexGuard<'_, MockState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn ensure_host(state: &MockState, host_id: &str) -> Result<(), McpBackendError> {
        if state.hosts.iter().any(|host| host.id == host_id) {
            Ok(())
        } else {
            Err(McpBackendError::not_found("host"))
        }
    }
}

impl Default for MockMcpBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl McpBackend for MockMcpBackend {
    async fn list_hosts(&self, request: ListHostsRequest) -> Result<Value, McpBackendError> {
        let state = self.state();
        let hosts = state
            .hosts
            .iter()
            .filter(|host| match request.group.as_deref() {
                None => true,
                Some("") => host.group.is_empty(),
                Some(group) => {
                    host.group == group
                        || host
                            .group
                            .strip_prefix(group)
                            .is_some_and(|suffix| suffix.starts_with('/'))
                }
            })
            .map(|host| {
                json!({
                    "id": host.id,
                    "name": host.name,
                    "address": host.address,
                    "group": host.group,
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({ "hosts": hosts }))
    }

    async fn list_sessions(&self, request: ListSessionsRequest) -> Result<Value, McpBackendError> {
        let state = self.state();
        let sessions = state
            .tasks
            .iter()
            .filter(|(_, task)| {
                request
                    .host_id
                    .as_deref()
                    .is_none_or(|host_id| task.host_id == host_id)
            })
            .map(|(id, task)| {
                json!({
                    "session_id": id,
                    "host_id": task.host_id,
                    "status": if task.running { "running" } else if task.cancelled { "stopped" } else { "exited" },
                    "exit_code": task.exit_code,
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({ "sessions": sessions }))
    }

    async fn terminal_start(
        &self,
        request: TerminalStartRequest,
    ) -> Result<Value, McpBackendError> {
        let (task_id, shared_state) = {
            let mut state = self.state();
            Self::ensure_host(&state, &request.host_id)?;
            let task_id = format!("task_{}", state.next_task_id);
            state.next_task_id = state.next_task_id.saturating_add(1);
            let initial = format!("$ {}\n", request.command);
            state.tasks.insert(
                task_id.clone(),
                MockTask {
                    host_id: request.host_id.clone(),
                    output: initial,
                    running: true,
                    cancelled: false,
                    exit_code: None,
                    handle: None,
                },
            );
            (task_id, Arc::clone(&self.state))
        };
        let background_id = task_id.clone();
        let handle = tokio::spawn(async move {
            for line in 1..=12_u32 {
                tokio::time::sleep(Duration::from_millis(15)).await;
                let mut state = shared_state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let Some(task) = state.tasks.get_mut(&background_id) else {
                    return;
                };
                if task.cancelled || !task.running {
                    return;
                }
                task.output.push_str(&format!("output line {line}\n"));
            }
            let mut state = shared_state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(task) = state.tasks.get_mut(&background_id)
                && !task.cancelled
            {
                task.running = false;
                task.exit_code = Some(0);
                task.output.push_str("completed\n");
            }
        });
        {
            let mut state = self.state();
            if let Some(task) = state.tasks.get_mut(&task_id) {
                task.handle = Some(handle);
            }
        }
        Ok(json!({
            "task_id": task_id,
            "status": "running",
            "host_id": request.host_id,
        }))
    }

    async fn terminal_poll(&self, request: TerminalPollRequest) -> Result<Value, McpBackendError> {
        let state = self.state();
        let task = state
            .tasks
            .get(&request.task_id)
            .ok_or_else(|| McpBackendError::not_found("task"))?;
        let bytes = task.output.as_bytes();
        let offset = usize::try_from(request.offset)
            .map_err(|_| McpBackendError::invalid_argument("offset is too large"))?;
        if offset > bytes.len() || !task.output.is_char_boundary(offset) {
            return Err(McpBackendError::invalid_argument("offset is invalid"));
        }
        let requested = usize::try_from(request.max_bytes.unwrap_or(65_536)).unwrap_or(65_536);
        let requested = requested.clamp(1, 1_048_576);
        let mut end = offset.saturating_add(requested).min(bytes.len());
        while end < bytes.len() && !task.output.is_char_boundary(end) {
            end += 1;
        }
        let chunk = &task.output[offset..end];
        Ok(json!({
            "task_id": request.task_id,
            "chunk": chunk,
            "offset": offset,
            "next_offset": end,
            "running": task.running,
            "exit_code": task.exit_code,
        }))
    }

    async fn terminal_stop(&self, request: TerminalStopRequest) -> Result<Value, McpBackendError> {
        let handle = {
            let mut state = self.state();
            let task = state
                .tasks
                .get_mut(&request.task_id)
                .ok_or_else(|| McpBackendError::not_found("task"))?;
            task.cancelled = true;
            task.running = false;
            task.exit_code = Some(130);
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
        let state = self.state();
        let forwards = state
            .forwards
            .values()
            .filter(|forward| {
                request
                    .host_id
                    .as_deref()
                    .is_none_or(|host_id| forward.host_id == host_id)
            })
            .map(forward_json)
            .collect::<Vec<_>>();
        Ok(json!({ "forwards": forwards }))
    }

    async fn forward_create(
        &self,
        request: ForwardCreateRequest,
    ) -> Result<Value, McpBackendError> {
        let forward = {
            let mut state = self.state();
            Self::ensure_host(&state, &request.host_id)?;
            let id = format!("fwd_{}", state.next_forward_id);
            state.next_forward_id = state.next_forward_id.saturating_add(1);
            let forward = MockForward {
                id: id.clone(),
                host_id: request.host_id,
                name: request.name.unwrap_or_else(|| id.clone()),
                mode: request.mode,
                listen_host: request
                    .listen_host
                    .unwrap_or_else(|| "127.0.0.1".to_owned()),
                listen_port: request.listen_port.unwrap_or(0),
                target_host: request.target_host,
                target_port: request.target_port,
                running: false,
            };
            state.forwards.insert(id, forward.clone());
            forward
        };
        Ok(forward_json(&forward))
    }

    async fn forward_start(&self, request: ForwardIdRequest) -> Result<Value, McpBackendError> {
        self.set_forward_running(&request.forward_id, true)
    }

    async fn forward_stop(&self, request: ForwardIdRequest) -> Result<Value, McpBackendError> {
        self.set_forward_running(&request.forward_id, false)
    }

    async fn forward_remove(&self, request: ForwardIdRequest) -> Result<Value, McpBackendError> {
        let forward = {
            let mut state = self.state();
            state
                .forwards
                .remove(&request.forward_id)
                .ok_or_else(|| McpBackendError::not_found("forward"))?
        };
        Ok(json!({
            "forward_id": forward.id,
            "removed": true,
        }))
    }

    async fn read_file(&self, request: FileReadRequest) -> Result<Value, McpBackendError> {
        let mut state = self.state();
        Self::ensure_host(&state, &request.host_id)?;
        let key = (request.host_id.clone(), request.path.clone());
        if !state.files.contains_key(&key) && request.path == "/etc/hostname" {
            state.files.insert(
                key.clone(),
                MockFile {
                    content: format!("{}\n", request.host_id),
                    revision: 1,
                },
            );
        }
        let file = state
            .files
            .get(&key)
            .ok_or_else(|| McpBackendError::not_found("file"))?;
        let offset = usize::try_from(request.offset)
            .map_err(|_| McpBackendError::invalid_argument("offset is too large"))?;
        let bytes = file.content.as_bytes();
        if offset > bytes.len() || !file.content.is_char_boundary(offset) {
            return Err(McpBackendError::invalid_argument("offset is invalid"));
        }
        let requested = usize::try_from(request.max_bytes.unwrap_or(65_536)).unwrap_or(65_536);
        let requested = requested.clamp(1, 1_048_576);
        let mut end = offset.saturating_add(requested).min(bytes.len());
        while end < bytes.len() && !file.content.is_char_boundary(end) {
            end += 1;
        }
        Ok(json!({
            "host_id": request.host_id,
            "path": request.path,
            "content": &file.content[offset..end],
            "offset": offset,
            "next_offset": end,
            "eof": end == bytes.len(),
            "revision": file.revision.to_string(),
        }))
    }

    async fn write_file(&self, request: FileWriteRequest) -> Result<Value, McpBackendError> {
        let mut state = self.state();
        Self::ensure_host(&state, &request.host_id)?;
        let key = (request.host_id.clone(), request.path.clone());
        let next_revision = match state.files.get(&key) {
            Some(file) => {
                if let Some(expected) = request.expected_revision.as_deref()
                    && expected != file.revision.to_string()
                {
                    return Err(McpBackendError::new("CONFLICT", "file revision changed"));
                }
                file.revision.saturating_add(1)
            }
            None => {
                if let Some(expected) = request.expected_revision.as_deref()
                    && !expected.is_empty()
                {
                    return Err(McpBackendError::new("CONFLICT", "file revision changed"));
                }
                1
            }
        };
        let written = request.content.len();
        state.files.insert(
            key,
            MockFile {
                content: request.content,
                revision: next_revision,
            },
        );
        Ok(json!({
            "host_id": request.host_id,
            "path": request.path,
            "bytes_written": written,
            "revision": next_revision.to_string(),
        }))
    }

    async fn local_proxy_status(
        &self,
        request: LocalProxyRequest,
    ) -> Result<Value, McpBackendError> {
        let state = self.state();
        Self::ensure_host(&state, &request.host_id)?;
        let proxy = state.proxies.get(&request.host_id);
        let running = proxy.is_some_and(|proxy| proxy.running);
        let remote_port = proxy.and_then(|proxy| proxy.remote_port);
        Ok(json!({
            "host_id": request.host_id,
            "running": running,
            "remote_port": remote_port,
            "server_proxy_url": remote_port.map(|port| format!("http://127.0.0.1:{port}")),
        }))
    }

    async fn local_proxy_test(&self, request: LocalProxyRequest) -> Result<Value, McpBackendError> {
        let state = self.state();
        Self::ensure_host(&state, &request.host_id)?;
        let running = state
            .proxies
            .get(&request.host_id)
            .is_some_and(|proxy| proxy.running);
        Ok(json!({
            "host_id": request.host_id,
            "ok": running,
            "message": if running { "local proxy is reachable" } else { "local proxy is not running" },
        }))
    }

    async fn local_proxy_start(
        &self,
        request: LocalProxyRequest,
    ) -> Result<Value, McpBackendError> {
        let mut state = self.state();
        Self::ensure_host(&state, &request.host_id)?;
        let remote_port = request.remote_port.unwrap_or(18080);
        state.proxies.insert(
            request.host_id.clone(),
            MockProxy {
                running: true,
                remote_port: Some(remote_port),
            },
        );
        Ok(json!({
            "host_id": request.host_id,
            "running": true,
            "remote_port": remote_port,
            "server_proxy_url": format!("http://127.0.0.1:{remote_port}"),
        }))
    }

    async fn local_proxy_stop(&self, request: LocalProxyRequest) -> Result<Value, McpBackendError> {
        let mut state = self.state();
        Self::ensure_host(&state, &request.host_id)?;
        if let Some(proxy) = state.proxies.get_mut(&request.host_id) {
            proxy.running = false;
        }
        Ok(json!({
            "host_id": request.host_id,
            "running": false,
        }))
    }

    async fn shutdown(&self) {
        let (handles, task_count) = {
            let mut state = self.state();
            let handles = state
                .tasks
                .values_mut()
                .filter_map(|task| {
                    task.running = false;
                    task.cancelled = true;
                    task.handle.take()
                })
                .collect::<Vec<_>>();
            let task_count = state.tasks.len();
            state.tasks.clear();
            for forward in state.forwards.values_mut() {
                forward.running = false;
            }
            for proxy in state.proxies.values_mut() {
                proxy.running = false;
            }
            (handles, task_count)
        };
        let _ = task_count;
        for handle in handles {
            handle.abort();
        }
    }
}

impl MockMcpBackend {
    fn set_forward_running(
        &self,
        forward_id: &str,
        running: bool,
    ) -> Result<Value, McpBackendError> {
        let mut state = self.state();
        let forward = state
            .forwards
            .get_mut(forward_id)
            .ok_or_else(|| McpBackendError::not_found("forward"))?;
        forward.running = running;
        Ok(forward_json(forward))
    }
}

fn forward_json(forward: &MockForward) -> Value {
    json!({
        "forward_id": forward.id,
        "host_id": forward.host_id,
        "name": forward.name,
        "mode": forward.mode.as_str(),
        "listen_host": forward.listen_host,
        "listen_port": forward.listen_port,
        "target_host": forward.target_host,
        "target_port": forward.target_port,
        "running": forward.running,
    })
}
